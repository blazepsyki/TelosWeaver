// Native VS Code UI over Phase 1 Local Core API 1.0 (Spec §17; H0 D12, UI-01~04, UI-06, UI-07, UI-10).
import * as vscode from "vscode";
import {
  CoreConnection,
  CoreOptions,
  safeMessage,
} from "./core";
import { RunFeed, formatRunEvent } from "./runFeed";
import { ConnectionError, CoreClient } from "./client";
import { IdempotentAction, KnownPlanStorage, PlanStore } from "./planStore";
import {
  ARTIFACT_SCHEME,
  ArtifactDescriptor,
  ArtifactDocumentProvider,
  TASK_SCHEME,
  TaskDocumentProvider,
  artifactDocumentUri,
  artifactLanguageId,
  artifactPickLabel,
  isDiffArtifact,
  taskDetailUri,
} from "./documents";
import { StatusTreeProvider, TelosTreeNode, phaseName } from "./tree";
import { RnReceiptLog, formatRnSendSummary } from "./rnReceipts";
import type { AgentSelection } from "./generated/ApiPlansCreateParams";
import type { Intervention } from "./generated/ApiInterventionsListResult";
import type { InterventionAnswer } from "./generated/ApiInterventionsAnswerParams";
import type { RnStatusResult } from "./generated/ApiRnStatusResult";

function fallbackStorage(): KnownPlanStorage {
  const map = new Map<string, unknown>();
  return {
    get: <T>(key: string) => map.get(key) as T | undefined,
    update: (key: string, value: unknown) => {
      map.set(key, value);
    },
  };
}

export function activate(context: vscode.ExtensionContext) {
  const connection = new CoreConnection();
  const storage: KnownPlanStorage = context.workspaceState ?? fallbackStorage();
  const planStore = new PlanStore(storage);
  const rnReceipts = new RnReceiptLog();
  let rnStatus: RnStatusResult | undefined;

  const output = vscode.window.createOutputChannel("TelosWeaver");
  const status = vscode.window.createStatusBarItem(
    vscode.StatusBarAlignment.Left,
    20,
  );
  const tree = new StatusTreeProvider(
    connection,
    planStore,
    () => rnStatus,
    () => rnReceipts.list(),
  );
  const view = vscode.window.createTreeView("telosWeaver.status", {
    treeDataProvider: tree,
  });
  const taskDocs = new TaskDocumentProvider(() => connection.client);
  const artifactDocs = new ArtifactDocumentProvider(() => connection.client);

  const feeds = new Set<RunFeed>();
  let observed: { root: string; runId: string; cursor: number } | undefined;
  let observedClient: CoreClient | undefined;
  let hydratedClient: CoreClient | undefined;
  let outputBytes = 0;

  const log = (value: string) => {
    const line = value.slice(0, 4096);
    outputBytes += Buffer.byteLength(line, "utf8");
    if (outputBytes > 256 * 1024) {
      output.clear();
      outputBytes = Buffer.byteLength(line, "utf8");
    }
    output.appendLine(line);
  };

  const update = () => {
    status.text = `$(plug) TelosWeaver: ${phaseName(connection.state)}`;
    status.tooltip =
      connection.state.message ||
      (connection.state.phase === "connected"
        ? connection.state.hello?.hostId
        : undefined) ||
      "Core 연결";
    status.command = "telosWeaver.connect";
    status.show();
    tree.refresh();
  };

  const disposeFeeds = () => {
    for (const feed of feeds) feed.dispose();
    feeds.clear();
    observedClient = undefined;
  };

  const refreshRnStatus = async (client: CoreClient) => {
    try {
      const next = await client.rnStatus();
      if (connection.client === client && connection.state.phase === "connected") {
        rnStatus = next;
        tree.refresh();
      }
    } catch {
      if (connection.client === client && connection.state.phase === "connected") {
        rnStatus = { available: false };
        tree.refresh();
      }
    }
  };

  const resumeObserved = async () => {
    const client = connection.client;
    const target = observed;
    if (
      !client ||
      !target ||
      target.root !== connection.state.root ||
      observedClient === client
    )
      return;
    observedClient = client;
    const feed = new RunFeed(
      client,
      target.runId,
      (event) => {
        target.cursor = event.sequence;
        log(formatRunEvent(event));
      },
      (error) => log(safeMessage(error)),
      target.cursor,
    );
    feeds.add(feed);
    try {
      await feed.start();
    } catch (error) {
      feed.dispose();
      log(safeMessage(error));
    }
  };

  planStore.on("change", () => tree.refresh());
  planStore.on("control", (line: string) => log(line));
  planStore.on("question", (planId: string, line: string) => {
    void vscode.window.showInformationMessage(line, "답하기").then((choice) => {
      if (choice === "답하기") {
        void vscode.commands.executeCommand(
          "telosWeaver.listInterventions",
          planId,
        );
      }
    });
  });

  planStore.on("merge", (_planId: string, line: string) => {
    void vscode.window.showInformationMessage(line);
  });

  let lastStatus: string | undefined;
  connection.on("state", (state) => {
    if (state.phase !== "connected") {
      disposeFeeds();
      rnStatus = undefined;
      rnReceipts.clear();
      if (hydratedClient) {
        hydratedClient = undefined;
        planStore.clearLive();
      }
    } else {
      const client = connection.client;
      if (client && state.root && hydratedClient !== client) {
        hydratedClient = client;
        void planStore.rehydrate(client, state.root);
        void refreshRnStatus(client);
      }
      void resumeObserved();
    }
    update();
    // Refresh the view on every Health response, but log transitions only (§17, REQ-016).
    const label = phaseName(state);
    if (label !== lastStatus) log(label);
    lastStatus = label;
  });

  function requireConnected(): { client: CoreClient; root: string } | undefined {
    if (!vscode.workspace.isTrusted) {
      void vscode.window.showWarningMessage(
        "Core에 연결하려면 Workspace를 신뢰해야 합니다.",
      );
      return;
    }
    const client = connection.client;
    const root = connection.state.root;
    if (!client || !root || connection.state.phase !== "connected") {
      void vscode.window.showWarningMessage(
        "먼저 Core에 연결해 주세요.",
      );
      return;
    }
    return { client, root };
  }

  /** 변경 요청을 실행합니다. 일시 오류 시 같은 멱등 키로 재시도를 제안합니다 (§17, SAFE-13). */
  async function runIdempotent<T>(
    action: IdempotentAction<T>,
    onSuccess: (result: T) => Promise<void> | void,
    customErrorMessage?: (error: ConnectionError) => string | undefined,
  ): Promise<T | undefined> {
    while (true) {
      try {
        const result = await action.run();
        await onSuccess(result);
        return result;
      } catch (error) {
        const custom =
          error instanceof ConnectionError
            ? customErrorMessage?.(error)
            : undefined;
        const message = custom ?? safeMessage(error);
        log(message);
        const retryable =
          error instanceof ConnectionError &&
          ["unavailable", "timeout", "internal"].includes(error.code);
        if (!retryable) {
          void vscode.window.showErrorMessage(message);
          return undefined;
        }
        const choice = await vscode.window.showErrorMessage(
          `${message} 같은 멱등 키로 다시 시도할까요?`,
          "다시 시도",
        );
        if (choice !== "다시 시도") return undefined;
      }
    }
  }

  async function selectedFolder(): Promise<vscode.WorkspaceFolder | undefined> {
    if (!vscode.workspace.isTrusted) {
      void vscode.window.showWarningMessage(
        "Core에 연결하려면 Workspace를 신뢰해야 합니다.",
      );
      return;
    }
    const folders = vscode.workspace.workspaceFolders;
    if (!folders?.length) {
      void vscode.window.showWarningMessage(
        "프로젝트 폴더를 먼저 열어 주세요.",
      );
      return;
    }
    const folder =
      folders.length === 1
        ? folders[0]
        : (
            await vscode.window.showQuickPick(
              folders.map((folder) => ({
                label: folder.name,
                description: folder.uri.fsPath,
                folder,
              })),
            )
          )?.folder;
    if (folder && !["file", "vscode-remote"].includes(folder.uri.scheme)) {
      void vscode.window.showWarningMessage(
        "실제 파일시스템의 Workspace만 지원합니다.",
      );
      return;
    }
    return folder;
  }

  async function openConnection(start: boolean): Promise<void> {
    const folder = await selectedFolder();
    if (!folder) return;
    const config = vscode.workspace.getConfiguration("telosWeaver", folder.uri);
    const options: CoreOptions = {
      executable: config.get<string>("corePath", ""),
      projectId: config.get<string>("projectId") || undefined,
      hostId: config.get<string>("hostId") || undefined,
    };
    if (start && vscode.env.remoteName && !options.hostId) {
      void vscode.window.showWarningMessage(
        "원격 Core를 시작하려면 실행 Host의 hostId를 설정해 주세요.",
      );
      return;
    }
    try {
      await connection.connect(folder.uri.fsPath, options, start);
    } catch (error) {
      const message = safeMessage(error);
      log(message);
      void vscode.window.showErrorMessage(message);
    }
  }

  async function pickPlanId(
    arg?: unknown,
    prompt = "대상 Plan ID를 입력해 주세요.",
  ): Promise<string | undefined> {
    if (typeof arg === "string" && arg.trim()) return arg.trim();
    if (arg && typeof arg === "object" && "kind" in arg) {
      const node = arg as TelosTreeNode;
      if (node.kind === "plan") return node.snapshot.planId;
      if (node.kind === "task" || node.kind === "run") return node.planId;
    }
    const known = planStore.allPlans();
    if (known.length > 0) {
      const picked = await vscode.window.showQuickPick(
        [
          ...known.map((snap) => ({
            label: snap.plan ? snap.plan.goal.slice(0, 60) : snap.planId,
            description: `${snap.plan?.status ?? snap.status} · ${snap.planId}`,
            planId: snap.planId as string | undefined,
          })),
          {
            label: "Plan ID 직접 입력…",
            description: "목록에 없는 Plan ID 지정",
            planId: undefined,
          },
        ],
        { placeHolder: "Plan을 선택해 주세요." },
      );
      if (!picked) return undefined;
      if (picked.planId) return picked.planId;
    }
    const entered = await vscode.window.showInputBox({
      prompt,
      validateInput: (v) =>
        v.trim().length > 0 && v.length <= 256
          ? undefined
          : "Plan ID를 입력해 주세요.",
    });
    return entered?.trim() || undefined;
  }

  async function pickTaskId(arg?: unknown): Promise<string | undefined> {
    if (typeof arg === "string" && arg.trim()) return arg.trim();
    if (arg && typeof arg === "object" && "kind" in arg) {
      const node = arg as TelosTreeNode;
      if (node.kind === "task") return node.task.spec.id;
      if (node.kind === "run") return node.taskId;
    }
    const tasks = planStore.allTasks();
    if (tasks.length > 0) {
      const picked = await vscode.window.showQuickPick(
        [
          ...tasks.map((task) => ({
            label: `[${task.spec.agent.role}] ${task.spec.objective.slice(0, 50) || task.spec.id}`,
            description: `${task.status} · ${task.spec.id}`,
            taskId: task.spec.id as string | undefined,
          })),
          {
            label: "Task ID 직접 입력…",
            description: "목록에 없는 Task ID 지정",
            taskId: undefined,
          },
        ],
        { placeHolder: "Task를 선택해 주세요." },
      );
      if (!picked) return undefined;
      if (picked.taskId) return picked.taskId;
    }
    const entered = await vscode.window.showInputBox({
      prompt: "조회하거나 제어할 Task ID를 입력해 주세요.",
      validateInput: (v) =>
        v.trim().length > 0 && v.length <= 256
          ? undefined
          : "Task ID를 입력해 주세요.",
    });
    return entered?.trim() || undefined;
  }

  async function openArtifactDocument(desc: ArtifactDescriptor): Promise<void> {
    const uri = artifactDocumentUri(desc);
    artifactDocs.refresh(uri);
    const doc = await vscode.workspace.openTextDocument(uri);
    const lang = artifactLanguageId(desc);
    if (isDiffArtifact(desc) || lang !== "plaintext") {
      try {
        await vscode.languages.setTextDocumentLanguage(doc, lang);
      } catch {
        // Ignore if the host does not support language switching in test doubles.
      }
    }
    await vscode.window.showTextDocument(doc, { preview: false });
  }

  async function answerInterventionFlow(
    client: CoreClient,
    interventionId: string,
    answer: InterventionAnswer,
  ): Promise<void> {
    const action = new IdempotentAction("intervention-answer", (key) =>
      client.answerIntervention({
        idempotencyKey: key,
        interventionId,
        answer,
      }),
    );
    await runIdempotent(
      action,
      (res) => {
        const text = res.accepted
          ? `개입 응답이 접수됐습니다 (${res.requestId}). 실제 적용 결과는 Journal에서 확인해 주세요.`
          : `개입 응답이 접수되지 않았습니다 (${res.requestId}).`;
        log(text);
        void vscode.window.showInformationMessage(text);
      },
      (err) =>
        err.code === "unsupported_method"
          ? "현재 Core는 개입 응답(interventions.answer)을 아직 지원하지 않습니다 (unsupported_method)."
          : undefined,
    );
  }

  const command = (name: string, handler: (...args: unknown[]) => unknown) =>
    context.subscriptions.push(vscode.commands.registerCommand(name, handler));

  // --- Core lifecycle commands (Spec §3.3, §17; OPS-01) ---
  command("telosWeaver.connect", () => openConnection(false));
  command("telosWeaver.startCore", () => openConnection(true));
  command("telosWeaver.disconnect", () => connection.disconnect());
  command("telosWeaver.refresh", async () => {
    try {
      await connection.refresh();
      if (connection.client) {
        await refreshRnStatus(connection.client);
        await planStore.refreshAll();
      }
    } catch (error) {
      void vscode.window.showErrorMessage(safeMessage(error));
    }
  });
  command("telosWeaver.showOutput", () => output.show());
  command("telosWeaver.selectCore", async () => {
    const files = await vscode.window.showOpenDialog({
      canSelectMany: false,
      canSelectFiles: true,
      canSelectFolders: false,
      openLabel: "Core 실행 파일 선택",
    });
    if (files?.[0]) {
      await vscode.workspace
        .getConfiguration("telosWeaver")
        .update("corePath", files[0].fsPath, vscode.ConfigurationTarget.Global);
    }
  });

  // --- Master View commands via QuickInput (Spec §17, H0 D12) ---
  command("telosWeaver.createPlan", async () => {
    const ctx = requireConnected();
    if (!ctx) return;
    const goal = await vscode.window.showInputBox({
      prompt: "새 Plan의 목표를 입력해 주세요.",
      placeHolder: "예: 모듈 문서를 검토하고 테스트를 보강해 주세요.",
      validateInput: (v) =>
        v.trim().length > 0 ? undefined : "목표를 입력해 주세요.",
    });
    if (!goal) return;

    const constraintsRaw = await vscode.window.showInputBox({
      prompt: "제약 사항 (선택, 세미콜론 ';'으로 여러 항목 구분, 비워도 됩니다)",
      placeHolder: "예: 기존 API 호환 유지; 새 의존성 추가 금지",
    });
    if (constraintsRaw === undefined) return;
    const constraints = constraintsRaw
      .split(/[;\r\n]+/)
      .map((s) => s.trim())
      .filter((s) => s.length > 0);

    const providerPick = await vscode.window.showQuickPick(
      [
        {
          label: "기본값 (Core 설정 사용)",
          description: "설정의 기본 마스터 Provider·모델을 사용합니다.",
          provider: undefined as string | undefined,
        },
        { label: "claude", description: "Claude CLI", provider: "claude" },
        { label: "codex", description: "Codex CLI", provider: "codex" },
        { label: "agy", description: "Antigravity CLI", provider: "agy" },
      ],
      { placeHolder: "마스터 Provider를 선택해 주세요 (선택 사항)." },
    );
    if (!providerPick) return;

    let master: AgentSelection | undefined;
    if (providerPick.provider) {
      const model = await vscode.window.showInputBox({
        prompt: `${providerPick.provider} 마스터 모델 (선택, 비우면 기본 모델 사용)`,
        placeHolder: "예: sonnet",
      });
      if (model === undefined) return;
      master = {
        provider: providerPick.provider,
        model: model.trim() ? model.trim() : null,
        role: "master",
      };
    }

    const action = new IdempotentAction("plan-create", (idempotencyKey) =>
      ctx.client.createPlan({
        idempotencyKey,
        goal: goal.trim(),
        constraints,
        ...(master ? { master } : {}),
      }),
    );
    await runIdempotent(action, async (created) => {
      const line = `Plan이 생성됐습니다 (${created.planId}, masterTask=${created.masterTaskId}). 첫 마스터 Turn이 백그라운드에서 진행됩니다.`;
      log(line);
      void vscode.window.showInformationMessage(line);
      await planStore.trackPlan(ctx.root, created.planId, ctx.client);
    });
  });

  command("telosWeaver.openPlan", async (arg?: unknown) => {
    const ctx = requireConnected();
    if (!ctx) return;
    const planId =
      typeof arg === "string" && arg.trim()
        ? arg.trim()
        : (
            await vscode.window.showInputBox({
              prompt: "열어 볼 기존 Plan ID를 입력해 주세요.",
              validateInput: (v) =>
                v.trim().length > 0 && v.length <= 256
                  ? undefined
                  : "Plan ID를 입력해 주세요.",
            })
          )?.trim();
    if (!planId) return;
    await planStore.trackPlan(ctx.root, planId, ctx.client);
    const snap = planStore.getPlan(planId);
    if (snap?.status === "not_found") {
      void vscode.window.showWarningMessage(
        `Core에서 Plan(${planId})을 찾을 수 없습니다 (not_found).`,
      );
    }
  });

  command("telosWeaver.removePlan", async (arg?: unknown) => {
    const root = connection.state.root;
    if (!root) return;
    const planId = await pickPlanId(arg, "목록에서 제거할 Plan ID");
    if (!planId) return;
    await planStore.untrackPlan(root, planId);
  });

  command("telosWeaver.sendPlanMessage", async (arg?: unknown) => {
    const ctx = requireConnected();
    if (!ctx) return;
    const planId = await pickPlanId(arg, "메시지를 보낼 Plan ID");
    if (!planId) return;
    const text = await vscode.window.showInputBox({
      prompt: `Plan(${planId}) 마스터에게 보낼 메시지 또는 답변을 입력해 주세요.`,
      validateInput: (v) =>
        v.trim().length > 0 ? undefined : "메시지를 입력해 주세요.",
    });
    if (!text) return;

    const action = new IdempotentAction("plan-message", (idempotencyKey) =>
      ctx.client.sendPlanMessage({
        idempotencyKey,
        planId,
        text: text.trim(),
      }),
    );
    await runIdempotent(action, (res) => {
      const line = `Plan(${planId})에 메시지가 접수됐습니다 (${res.messageId}). 마스터 Turn 결과는 출력 창과 상태 트리에서 확인해 주세요.`;
      log(line);
      void vscode.window.showInformationMessage(line);
    });
  });

  command("telosWeaver.cancelPlan", async (arg?: unknown) => {
    const ctx = requireConnected();
    if (!ctx) return;
    const planId = await pickPlanId(arg, "취소할 Plan ID");
    if (!planId) return;
    const reason = await vscode.window.showInputBox({
      prompt: "취소 사유를 입력해 주세요 (비우면 기본 사유 사용).",
      value: "사용자 요청으로 Plan 취소",
    });
    if (reason === undefined) return;
    const confirm = await vscode.window.showWarningMessage(
      `Plan(${planId})의 진행 중인 작업 취소를 요청할까요?`,
      { modal: true },
      "취소 요청",
    );
    if (confirm !== "취소 요청") return;

    const action = new IdempotentAction("plan-cancel", (idempotencyKey) =>
      ctx.client.cancelPlan({
        idempotencyKey,
        planId,
        reason: reason.trim() || "사용자 요청으로 Plan 취소",
      }),
    );
    await runIdempotent(action, (res) => {
      const line = res.accepted
        ? `Plan(${planId}) 취소 요청이 접수됐습니다 (${res.requestId}). 실제 종료 상태는 Journal 갱신으로 확인해 주세요.`
        : `Plan(${planId})에 취소할 진행 중 작업이 없어 접수되지 않았습니다 (${res.requestId}).`;
      log(line);
      void vscode.window.showInformationMessage(line);
    });
  });

  command("telosWeaver.cancelTask", async (arg?: unknown) => {
    const ctx = requireConnected();
    if (!ctx) return;
    const taskId = await pickTaskId(arg);
    if (!taskId) return;
    const reason = await vscode.window.showInputBox({
      prompt: "Task 취소 사유를 입력해 주세요 (비우면 기본 사유 사용).",
      value: "사용자 요청으로 Task 취소",
    });
    if (reason === undefined) return;
    const confirm = await vscode.window.showWarningMessage(
      `Task(${taskId}) 취소를 요청할까요?`,
      { modal: true },
      "취소 요청",
    );
    if (confirm !== "취소 요청") return;

    const action = new IdempotentAction("task-cancel", (idempotencyKey) =>
      ctx.client.cancelTask({
        idempotencyKey,
        taskId,
        reason: reason.trim() || "사용자 요청으로 Task 취소",
      }),
    );
    await runIdempotent(action, (res) => {
      const line = res.accepted
        ? `Task(${taskId}) 취소 요청이 접수됐습니다 (${res.requestId}). 실제 종료 상태는 Journal 갱신으로 확인해 주세요.`
        : `Task(${taskId}) 취소 요청이 접수되지 않았습니다 (${res.requestId}).`;
      log(line);
      void vscode.window.showInformationMessage(line);
    });
  });

  // --- Task detail virtual document (Spec §17, UI-06) ---
  command("telosWeaver.inspectTask", async (arg?: unknown) => {
    const ctx = requireConnected();
    if (!ctx) return;
    const taskId = await pickTaskId(arg);
    if (!taskId) return;
    try {
      const uri = taskDetailUri(taskId);
      taskDocs.refresh(uri);
      const doc = await vscode.workspace.openTextDocument(uri);
      try {
        await vscode.languages.setTextDocumentLanguage(doc, "markdown");
      } catch {}
      await vscode.window.showTextDocument(doc, { preview: false });
    } catch (error) {
      const message = safeMessage(error);
      log(message);
      void vscode.window.showErrorMessage(message);
    }
  });

  // --- Artifact and Diff virtual document (Spec §17, UI-04, GIT-04) ---
  command("telosWeaver.openArtifact", async (arg?: unknown) => {
    const ctx = requireConnected();
    if (!ctx) return;
    try {
      if (
        arg &&
        typeof arg === "object" &&
        "artifactId" in arg &&
        "versionId" in arg
      ) {
        await openArtifactDocument(arg as ArtifactDescriptor);
        return;
      }
      let taskId: string | undefined;
      if (arg && typeof arg === "object" && "kind" in arg) {
        const node = arg as TelosTreeNode;
        if (node.kind === "task") taskId = node.task.spec.id;
        else if (node.kind === "run") taskId = node.taskId;
      }
      if (!taskId) {
        const tasks = planStore.allTasks();
        if (tasks.length > 0) {
          const picked = await vscode.window.showQuickPick(
            [
              ...tasks.map((task) => ({
                label: `[${task.spec.agent.role}] ${task.spec.objective.slice(0, 50) || task.spec.id}`,
                description: `${task.status} · ${task.spec.id}`,
                taskId: task.spec.id as string | undefined,
              })),
              {
                label: "Artifact ID / Version ID 직접 입력…",
                description: "Task 조회 없이 바로 열기",
                taskId: undefined,
              },
            ],
            { placeHolder: "Artifact를 조회할 Task를 선택해 주세요." },
          );
          if (!picked) return;
          taskId = picked.taskId;
        }
      }

      if (taskId) {
        const detail = await ctx.client.inspectTask({ taskId });
        if (detail.artifacts.length === 0) {
          void vscode.window.showInformationMessage(
            `Task(${taskId})에 등록된 Artifact가 없습니다.`,
          );
          return;
        }
        const picked = await vscode.window.showQuickPick(
          detail.artifacts.map((art) => ({
            label: artifactPickLabel(art),
            description: `${art.artifactId}/${art.versionId} · ${art.contentType}`,
            art,
          })),
          { placeHolder: "열어 볼 Artifact Version을 선택해 주세요." },
        );
        if (!picked) return;
        await openArtifactDocument({
          artifactId: picked.art.artifactId,
          versionId: picked.art.versionId,
          outputName: picked.art.outputName,
          kind: picked.art.kind,
          contentType: picked.art.contentType,
        });
        return;
      }

      const artifactId = await vscode.window.showInputBox({
        prompt: "열어 볼 Artifact ID를 입력해 주세요.",
        validateInput: (v) =>
          v.trim().length > 0 ? undefined : "Artifact ID를 입력해 주세요.",
      });
      if (!artifactId) return;
      const versionId = await vscode.window.showInputBox({
        prompt: "열어 볼 Artifact Version ID를 입력해 주세요.",
        validateInput: (v) =>
          v.trim().length > 0 ? undefined : "Version ID를 입력해 주세요.",
      });
      if (!versionId) return;
      const outputName = await vscode.window.showInputBox({
        prompt: "출력 이름 (선택, workspace-diff 입력 시 diff 언어로 열립니다)",
      });
      if (outputName === undefined) return;
      await openArtifactDocument({
        artifactId: artifactId.trim(),
        versionId: versionId.trim(),
        outputName: outputName.trim() || undefined,
      });
    } catch (error) {
      const message = safeMessage(error);
      log(message);
      void vscode.window.showErrorMessage(message);
    }
  });

  // --- Interventions (Spec §17, UI-03) ---
  command("telosWeaver.listInterventions", async (arg?: unknown) => {
    const ctx = requireConnected();
    if (!ctx) return;
    const planId = await pickPlanId(arg, "개입 목록을 조회할 Plan ID");
    if (!planId) return;
    try {
      const list = await ctx.client.listInterventions({ planId });
      if (list.interventions.length === 0) {
        const msg = `현재 대기 중인 사용자 개입 요청이 없습니다 (${planId}).`;
        log(msg);
        void vscode.window.showInformationMessage(msg);
        return;
      }
      const picked = await vscode.window.showQuickPick(
        list.interventions.map((item: Intervention) => ({
          label: `[${item.kind === "approval" ? "승인" : "질문"}] ${item.summary}`,
          description: `${item.interventionId}${item.taskId ? ` · task=${item.taskId}` : ""}`,
          detail: item.reason,
          item,
        })),
        { placeHolder: "응답할 사용자 개입 요청을 선택해 주세요." },
      );
      if (!picked) return;
      const item = picked.item;
      let answer: InterventionAnswer | undefined;
      if (item.kind === "approval") {
        const target = item.targets?.[0];
        const decision = await vscode.window.showQuickPick(
          [
            { label: "허용 (allow)", value: "allow" as const },
            { label: "거부 (deny)", value: "deny" as const },
            ...(target
              ? [
                  {
                    label: "변경 내용 보기",
                    description: "Diff를 연 뒤 알림에서 결정합니다.",
                    value: "view" as const,
                  },
                ]
              : []),
          ],
          { placeHolder: `승인 요청 응답: ${item.summary}` },
        );
        if (!decision) return;
        let value = decision.value;
        if (value === "view" && target) {
          await openArtifactDocument({
            ...target,
            outputName: "workspace-diff",
          });
          // 알림은 문서를 읽는 동안 남아 있습니다. 닫으면 요청은 대기 상태 그대로입니다.
          const chosen = await vscode.window.showInformationMessage(
            item.summary,
            "허용",
            "거부",
          );
          if (!chosen) return;
          value = chosen === "허용" ? "allow" : "deny";
        }
        if (value === "view") return;
        answer = { kind: "approval", answer: value };
      } else if (item.options.length > 0) {
        const chosen = await vscode.window.showQuickPick(
          [
            ...item.options.map((option) => ({ label: option, custom: false })),
            { label: "직접 텍스트 입력…", custom: true },
          ],
          { placeHolder: item.summary },
        );
        if (!chosen) return;
        if (chosen.custom) {
          const text = await vscode.window.showInputBox({
            prompt: item.summary,
            validateInput: (v) =>
              v.trim().length > 0 ? undefined : "답변을 입력해 주세요.",
          });
          if (!text) return;
          answer = { kind: "text", text: text.trim() };
        } else {
          answer = { kind: "choice", option: chosen.label };
        }
      } else {
        const text = await vscode.window.showInputBox({
          prompt: item.summary,
          validateInput: (v) =>
            v.trim().length > 0 ? undefined : "답변을 입력해 주세요.",
        });
        if (!text) return;
        answer = { kind: "text", text: text.trim() };
      }
      await answerInterventionFlow(ctx.client, item.interventionId, answer);
    } catch (error) {
      const message = safeMessage(error);
      log(message);
      void vscode.window.showErrorMessage(message);
    }
  });

  command("telosWeaver.answerIntervention", async (arg?: unknown) => {
    const ctx = requireConnected();
    if (!ctx) return;
    const interventionId =
      typeof arg === "string" && arg.trim()
        ? arg.trim()
        : (
            await vscode.window.showInputBox({
              prompt: "응답할 개입 요청 ID (interventionId)",
              validateInput: (v) =>
                v.trim().length > 0 ? undefined : "개입 ID를 입력해 주세요.",
            })
          )?.trim();
    if (!interventionId) return;
    const kindPick = await vscode.window.showQuickPick(
      [
        { label: "텍스트 답변 (text)", answerKind: "text" as const },
        { label: "선택지 답변 (choice)", answerKind: "choice" as const },
        { label: "승인 허용 (allow)", answerKind: "allow" as const },
        { label: "승인 거부 (deny)", answerKind: "deny" as const },
      ],
      { placeHolder: "응답 형식을 선택해 주세요." },
    );
    if (!kindPick) return;
    let answer: InterventionAnswer;
    if (kindPick.answerKind === "allow" || kindPick.answerKind === "deny") {
      answer = { kind: "approval", answer: kindPick.answerKind };
    } else {
      const value = await vscode.window.showInputBox({
        prompt:
          kindPick.answerKind === "choice"
            ? "선택할 항목 값을 입력해 주세요."
            : "답변 내용을 입력해 주세요.",
        validateInput: (v) =>
          v.trim().length > 0 ? undefined : "내용을 입력해 주세요.",
      });
      if (!value) return;
      answer =
        kindPick.answerKind === "choice"
          ? { kind: "choice", option: value.trim() }
          : { kind: "text", text: value.trim() };
    }
    await answerInterventionFlow(ctx.client, interventionId, answer);
  });

  // --- Controlled RN messaging (Spec §12.2, §17; COMM-05, COMM-08, DELEG-09) ---
  command("telos.rnSend", async () => {
    const ctx = requireConnected();
    if (!ctx) return;

    const hostId = await vscode.window.showInputBox({
      prompt: "대상 Endpoint의 Host ID를 입력해 주세요.",
      value: connection.state.hello?.hostId ?? "",
      validateInput: (v) =>
        v.trim().length > 0 ? undefined : "Host ID를 입력해 주세요.",
    });
    if (!hostId) return;

    const provider = await vscode.window.showInputBox({
      prompt: "대상 Endpoint의 Provider를 입력해 주세요 (예: claude, codex, agy).",
      validateInput: (v) =>
        v.trim().length > 0 ? undefined : "Provider를 입력해 주세요.",
    });
    if (!provider) return;

    const nativeSessionId = await vscode.window.showInputBox({
      prompt: "대상 Endpoint의 Native Session ID를 입력해 주세요.",
      validateInput: (v) =>
        v.trim().length > 0 ? undefined : "Native Session ID를 입력해 주세요.",
    });
    if (!nativeSessionId) return;

    const fingerprint = await vscode.window.showInputBox({
      prompt: "대상 Endpoint의 Fingerprint를 입력해 주세요.",
      validateInput: (v) =>
        v.trim().length > 0 ? undefined : "Fingerprint를 입력해 주세요.",
    });
    if (!fingerprint) return;

    const text = await vscode.window.showInputBox({
      prompt: "전송할 메시지 본문을 입력해 주세요.",
      validateInput: (v) =>
        v.trim().length > 0 ? undefined : "메시지 본문을 입력해 주세요.",
    });
    if (!text) return;

    const ttlRaw = await vscode.window.showInputBox({
      prompt: "TTL(초, 기본 300)",
      value: "300",
      validateInput: (v) => {
        const trimmed = v.trim();
        if (!trimmed) return undefined;
        if (!/^\d+$/.test(trimmed)) return "0 이상의 정수를 입력해 주세요.";
        const parsed = Number(trimmed);
        return Number.isSafeInteger(parsed) && parsed <= 0xffffffff
          ? undefined
          : "유효한 TTL(초)을 입력해 주세요.";
      },
    });
    if (ttlRaw === undefined) return;
    const trimmedTtl = ttlRaw.trim();
    const ttlSecs = trimmedTtl ? Number(trimmedTtl) : 300;
    if (
      !Number.isSafeInteger(ttlSecs) ||
      ttlSecs < 0 ||
      ttlSecs > 0xffffffff
    ) {
      void vscode.window.showWarningMessage(
        "TTL(초) 형식이 올바르지 않습니다.",
      );
      return;
    }

    const action = new IdempotentAction("rn-send", (idempotencyKey) =>
      ctx.client.rnSend({
        idempotencyKey,
        endpoint: {
          hostId: hostId.trim(),
          provider: provider.trim(),
          nativeSessionId: nativeSessionId.trim(),
          fingerprint: fingerprint.trim(),
        },
        text: text.trim(),
        ttlSecs,
      }),
    );
    await runIdempotent(action, (res) => {
      rnReceipts.record(res);
      tree.refresh();
      const summary = formatRnSendSummary(res);
      log(summary);
      void vscode.window.showInformationMessage(summary);
    });
  });

  // --- Per-run output feed (Spec §15, §17; UI-02) ---
  command("telosWeaver.watchRun", async (arg?: unknown) => {
    if (!vscode.workspace.isTrusted || !connection.client) return;
    let runId: string | undefined;
    if (typeof arg === "string" && arg.trim()) {
      runId = arg.trim();
    } else if (arg && typeof arg === "object" && "kind" in arg) {
      const node = arg as TelosTreeNode;
      if (node.kind === "run") runId = node.run.runId;
    }
    if (!runId) {
      const runs = planStore.allRuns();
      if (runs.length > 0) {
        const picked = await vscode.window.showQuickPick(
          [
            ...runs.map((run) => ({
              label: `Run #${run.attempt} (${run.runId})`,
              description: `${run.status} · task=${run.taskId} · ${run.provider}`,
              runId: run.runId as string | undefined,
            })),
            {
              label: "Run ID 직접 입력…",
              description: "목록에 없는 Run ID 지정",
              runId: undefined,
            },
          ],
          { placeHolder: "출력을 구독할 Run을 선택해 주세요." },
        );
        if (!picked) return;
        runId = picked.runId;
      }
    }
    if (!runId) {
      const entered = await vscode.window.showInputBox({
        prompt: "조회할 Run ID",
        validateInput: (value) =>
          value.trim().length > 0 && value.length <= 256
            ? undefined
            : "Run ID를 입력해 주세요.",
      });
      runId = entered?.trim();
    }
    if (!runId || !connection.client) return;
    disposeFeeds();
    observed = { root: connection.state.root!, runId, cursor: 0 };
    await resumeObserved();
    output.show();
  });

  context.subscriptions.push(
    vscode.workspace.registerTextDocumentContentProvider(TASK_SCHEME, taskDocs),
    vscode.workspace.registerTextDocumentContentProvider(
      ARTIFACT_SCHEME,
      artifactDocs,
    ),
    {
      dispose: () => {
        connection.removeAllListeners();
        planStore.removeAllListeners();
        planStore.clearLive();
        disposeFeeds();
        connection.disconnect();
      },
    },
    output,
    status,
    tree,
    view,
    taskDocs,
    artifactDocs,
  );
  update();

  return {
    state: () => connection.state,
    rnStatus: () => rnStatus,
    rnReceipts: () => rnReceipts.list(),
    plans: () => planStore.allPlans(),
    client: () => connection.client,
    disconnect: () => connection.disconnect(),
  };
}

export function deactivate(): void {}
