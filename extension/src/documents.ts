// Read-only virtual documents for Task detail and Artifact/Diff viewing (Spec §17; UI-04, UI-06, GIT-04).
import * as vscode from "vscode";
import {
  ConnectionError,
  CoreClient,
  MAX_ARTIFACT_READ_BYTES,
} from "./client";
import type { ArtifactVersionRef } from "./generated/ApiArtifactsReadParams";
import type {
  ArtifactVersion,
  TasksInspectResult,
} from "./generated/ApiTasksInspectResult";

export const TASK_SCHEME = "telos-task";
export const ARTIFACT_SCHEME = "telos-artifact";
/** H0 D2 기본 Artifact Version 크기 상한(64 MiB). */
export const MAX_TOTAL_ARTIFACT_BYTES = 64 * 1024 * 1024;

export interface LoadedArtifact {
  contentType: string;
  totalBytes: number;
  data: Buffer;
}

export interface ArtifactDescriptor {
  artifactId: string;
  versionId: string;
  outputName?: string;
  kind?: string;
  contentType?: string;
}

/** `artifacts.read`로 512 KiB 이하 Base64 조각을 끝까지 읽어 합칩니다 (§17, UI-04). */
export async function readArtifactAll(
  client: CoreClient,
  artifact: ArtifactVersionRef,
  chunkLimit = MAX_ARTIFACT_READ_BYTES,
): Promise<LoadedArtifact> {
  if (
    !Number.isSafeInteger(chunkLimit) ||
    chunkLimit <= 0 ||
    chunkLimit > MAX_ARTIFACT_READ_BYTES
  ) {
    throw new ConnectionError("invalid_request", "Artifact 읽기 크기가 잘못됐습니다.");
  }
  const chunks: Buffer[] = [];
  let offset = 0;
  let contentType = "application/octet-stream";
  let totalBytes = 0;

  while (true) {
    const res = await client.readArtifact({
      artifact,
      offset,
      limit: chunkLimit,
    });
    if (res.offset !== offset) {
      throw new ConnectionError(
        "protocol",
        "Artifact 읽기 응답의 offset이 요청과 일치하지 않습니다.",
      );
    }
    if (res.totalBytes > MAX_TOTAL_ARTIFACT_BYTES) {
      throw new ConnectionError(
        "limit",
        "Artifact 크기가 표시 상한(64 MiB)을 초과합니다.",
      );
    }
    contentType = res.contentType;
    totalBytes = res.totalBytes;
    const bytes = Buffer.from(res.dataBase64, "base64");
    if (!res.eof && bytes.length === 0) {
      throw new ConnectionError(
        "protocol",
        "Artifact 읽기 응답이 끝(eof) 없이 비어 있습니다.",
      );
    }
    offset += bytes.length;
    if (offset > MAX_TOTAL_ARTIFACT_BYTES) {
      throw new ConnectionError(
        "limit",
        "Artifact 크기가 표시 상한(64 MiB)을 초과합니다.",
      );
    }
    chunks.push(bytes);
    if (res.eof) break;
  }

  return {
    contentType,
    totalBytes,
    data: Buffer.concat(chunks),
  };
}

export function isDiffArtifact(info: {
  outputName?: string;
  kind?: string;
  contentType?: string;
}): boolean {
  if (info.outputName === "workspace-diff") return true;
  if (info.kind === "diff") return true;
  const ct = (info.contentType ?? "").toLowerCase();
  return ct === "text/x-diff" || ct === "text/x-patch";
}

export function artifactLanguageId(info: {
  outputName?: string;
  kind?: string;
  contentType?: string;
}): string {
  if (isDiffArtifact(info)) return "diff";
  const ct = (info.contentType ?? "").toLowerCase();
  if (info.kind === "structured" || ct.includes("json")) return "json";
  if (ct.includes("markdown")) return "markdown";
  return "plaintext";
}

export function artifactExtension(info: {
  outputName?: string;
  kind?: string;
  contentType?: string;
}): string {
  const lang = artifactLanguageId(info);
  if (lang === "diff") return ".diff";
  if (lang === "json") return ".json";
  if (lang === "markdown") return ".md";
  return ".txt";
}

export function decodeArtifactText(loaded: LoadedArtifact): string {
  const ct = loaded.contentType.toLowerCase();
  if (
    ct === "application/octet-stream" ||
    ct.startsWith("image/") ||
    ct.startsWith("audio/") ||
    ct.startsWith("video/")
  ) {
    return `[바이너리 Artifact: ${loaded.contentType}, ${loaded.totalBytes} bytes — 텍스트 미리보기를 지원하지 않습니다.]`;
  }
  try {
    return new TextDecoder("utf-8", { fatal: true }).decode(loaded.data);
  } catch {
    return `[UTF-8이 아닌 Artifact: ${loaded.contentType}, ${loaded.totalBytes} bytes — 텍스트 미리보기를 지원하지 않습니다.]`;
  }
}

export function taskDetailUri(taskId: string): vscode.Uri {
  return vscode.Uri.from({
    scheme: TASK_SCHEME,
    path: `/${encodeURIComponent(taskId)}.md`,
    query: `taskId=${encodeURIComponent(taskId)}`,
  });
}

export function artifactDocumentUri(desc: ArtifactDescriptor): vscode.Uri {
  const baseName = (desc.outputName || desc.artifactId).replace(
    /[^\w.-]+/g,
    "_",
  );
  const ext = artifactExtension(desc);
  const query = new URLSearchParams({
    artifactId: desc.artifactId,
    versionId: desc.versionId,
  });
  if (desc.outputName) query.set("outputName", desc.outputName);
  if (desc.kind) query.set("kind", desc.kind);
  if (desc.contentType) query.set("contentType", desc.contentType);
  return vscode.Uri.from({
    scheme: ARTIFACT_SCHEME,
    path: `/${baseName}-${desc.versionId.slice(0, 12)}${ext}`,
    query: query.toString(),
  });
}

export function parseArtifactQuery(
  query: string,
): ArtifactDescriptor | undefined {
  const params = new URLSearchParams(query);
  const artifactId = params.get("artifactId");
  const versionId = params.get("versionId");
  if (!artifactId || !versionId) return undefined;
  return {
    artifactId,
    versionId,
    outputName: params.get("outputName") ?? undefined,
    kind: params.get("kind") ?? undefined,
    contentType: params.get("contentType") ?? undefined,
  };
}

/** `tasks.inspect` 응답을 읽기 전용 Markdown 문서로 정리합니다 (UI-06). */
export function formatTaskDetail(detail: TasksInspectResult): string {
  const { task } = detail;
  const spec = task.spec;
  const lines: string[] = [];

  const providerModel = spec.agent.model
    ? `${spec.agent.provider}/${spec.agent.model}`
    : spec.agent.provider;

  lines.push(`# Task 상세: ${spec.id}`);
  lines.push("");
  lines.push("## 기본 정보");
  lines.push(`- **Task ID**: \`${spec.id}\` (Revision ${spec.revision}, stateVersion ${task.stateVersion})`);
  lines.push(`- **Plan ID**: \`${spec.planId}\` / **Project ID**: \`${spec.projectId}\``);
  if (spec.parentTaskId) {
    lines.push(`- **상위 Task**: \`${spec.parentTaskId}\` (위임 깊이 ${task.delegationDepth})`);
  } else {
    lines.push(`- **위임 깊이**: ${task.delegationDepth}`);
  }
  lines.push(`- **상태**: ${task.status}`);
  lines.push(`- **역할 / 유형**: ${spec.agent.role} / ${spec.type}`);
  lines.push(`- **Provider / Model**: ${providerModel}`);
  lines.push(`- **Host / Workspace**: ${spec.workspace.hostId} (${spec.workspace.mode}, ${spec.workspace.readOnly ? "읽기 전용" : "쓰기 허용"}${spec.workspace.workspaceId ? `, ${spec.workspace.workspaceId}` : ""})`);
  lines.push(`- **생성 / 갱신**: ${task.createdAt} / ${task.updatedAt}`);
  lines.push(`- **조회 Journal 커서**: ${detail.cursor}`);

  if (task.wait) {
    lines.push("");
    lines.push("## 대기 상태 (Wait)");
    lines.push(`- **복귀 예정 상태**: ${task.wait.resumeStatus}`);
    lines.push(
      `- **대기 대상**: ${task.wait.waitingFor.length > 0 ? task.wait.waitingFor.join(", ") : "(없음)"}`,
    );
    if (task.wait.deadline) {
      lines.push(`- **기한**: ${task.wait.deadline}`);
    }
  }

  lines.push("");
  lines.push("## 계약 (Contract)");
  lines.push(`- **목표**: ${spec.objective}`);
  lines.push(
    `- **제약 사항**: ${spec.constraints.length > 0 ? spec.constraints.join("; ") : "(없음)"}`,
  );
  lines.push(
    `- **선행 Task**: ${spec.dependencies.length > 0 ? spec.dependencies.join(", ") : "(없음)"}`,
  );
  lines.push(
    `- **Profile**: 권한 \`${spec.permissionProfileId}\`, 예산 \`${spec.budgetProfileId}\`, 완료 \`${spec.completionPolicyId}\``,
  );

  lines.push("");
  lines.push("### 입력 계약 (Inputs)");
  if (spec.inputs.length === 0) {
    lines.push("- (없음)");
  } else {
    for (const input of spec.inputs) {
      if (input.source === "artifact") {
        lines.push(
          `- \`${input.name}\`: artifact \`${input.ref.artifactId}/${input.ref.versionId}\``,
        );
      } else {
        lines.push(
          `- \`${input.name}\`: task-output \`${input.producerTaskId}@r${input.producerTaskRevision}:${input.outputName}\``,
        );
      }
    }
  }

  lines.push("");
  lines.push("### 출력 계약 (Outputs)");
  if (spec.outputs.length === 0) {
    lines.push("- (없음)");
  } else {
    for (const out of spec.outputs) {
      const req = out.required ? "필수" : "선택";
      const extra = [
        out.contentType ? `contentType=${out.contentType}` : undefined,
        out.relativePath ? `path=${out.relativePath}` : undefined,
        out.schemaId ? `schema=${out.schemaId}` : undefined,
      ]
        .filter(Boolean)
        .join(", ");
      lines.push(
        `- \`${out.name}\` (${out.kind}, ${req}, ${out.minCount}..${out.maxCount})${extra ? ` — ${extra}` : ""}`,
      );
    }
  }

  lines.push("");
  lines.push("### 검증 계약 (Validation Contracts)");
  if (spec.validation.length === 0) {
    lines.push("- (없음)");
  } else {
    for (const val of spec.validation) {
      const req = val.required ? "필수" : "선택";
      lines.push(
        `- \`${val.id}\`: ${val.kind} (${req}, rev ${val.revision}), 대상 출력: ${val.targetOutputNames.join(", ") || "(전체)"}`,
      );
    }
  }

  lines.push("");
  lines.push(`## 산출물 Version (Artifacts: ${detail.artifacts.length})`);
  if (detail.artifacts.length === 0) {
    lines.push("- (등록된 산출물 없음)");
  } else {
    for (const art of detail.artifacts) {
      const diffMark = isDiffArtifact(art) ? " [Diff]" : "";
      lines.push(
        `- **${art.outputName}**${diffMark} (\`${art.kind}\`, ${art.contentType}, ${art.sizeBytes} bytes) — \`${art.artifactId}/${art.versionId}\`, run=\`${art.runId}\`, checksum=\`${art.checksum}\`${art.sourceRevision ? `, source=\`${art.sourceRevision}\`` : ""}`,
      );
    }
  }

  if (detail.diffs.length > 0) {
    lines.push("");
    lines.push(`## Diff 요약 (${detail.diffs.length})`);
    for (const diff of detail.diffs) {
      lines.push(
        `- Workspace \`${diff.workspaceId}\`: \`${diff.baseRevision}\` → \`${diff.targetRevision}\`, Diff Artifact \`${diff.diff.artifactId}/${diff.diff.versionId}\` (${diff.files.length}개 파일)`,
      );
      for (const file of diff.files) {
        if (file.change === "renamed") {
          lines.push(`  - renamed: \`${file.from}\` → \`${file.path}\``);
        } else {
          lines.push(`  - ${file.change}: \`${file.path}\``);
        }
      }
    }
  }

  lines.push("");
  lines.push(`## 실행 기록 (Runs: ${detail.runs.length})`);
  if (detail.runs.length === 0) {
    lines.push("- (실행 기록 없음)");
  } else {
    for (const run of detail.runs) {
      lines.push(
        `- \`${run.runId}\` (rev ${run.taskRevision}, attempt ${run.attempt}): **${run.status}**${run.outcome ? ` / outcome=${run.outcome}` : ""}, provider=${run.provider}, host=${run.hostId}, session=${run.sessionMode}, 시작=${run.createdAt}${run.finishedAt ? `, 종료=${run.finishedAt}` : ""}${run.failureReason ? `, 이유=${run.failureReason.replace(/\s+/g, " ")}` : ""}`,
      );
    }
  }

  lines.push("");
  lines.push(`## 실행 결과 (Results: ${detail.results.length})`);
  if (detail.results.length === 0) {
    lines.push("- (없음 — 산출물 Version 목록을 참고해 주세요.)");
  } else {
    for (const res of detail.results) {
      lines.push(
        `- Run \`${res.runId}\` (rev ${res.taskRevision}, outcome=${res.executionOutcome}): ${res.summary}`,
      );
      if (res.unresolved.length > 0) {
        lines.push(`  - 미해결: ${res.unresolved.join("; ")}`);
      }
      if (res.artifacts.length > 0) {
        lines.push(
          `  - 참조 Artifact: ${res.artifacts.map((a) => `${a.artifactId}/${a.versionId}`).join(", ")}`,
        );
      }
    }
  }

  lines.push("");
  lines.push(`## 문맥 Snapshot (Snapshots: ${detail.snapshots.length})`);
  if (detail.snapshots.length === 0) {
    lines.push("- (없음)");
  } else {
    for (const snap of detail.snapshots) {
      lines.push(
        `- \`${snap.snapshotId}\` (run=\`${snap.runId}\`, 전략=${snap.strategy}, 시각=${snap.createdAt})`,
      );
      lines.push(
        `  - 환경: host=${snap.environment.hostId}, cli=${snap.environment.cliVersion}, workspace=${snap.environment.workspaceId}${snap.environment.cwd ? `, cwd=${snap.environment.cwd}` : ""}`,
      );
      if (snap.fallback) {
        lines.push(
          `  - 전략 대체: ${snap.fallback.requested} → ${snap.fallback.used} (사유: ${snap.fallback.reason})`,
        );
      }
      if (snap.git) {
        lines.push(
          `  - Git 기준: base=\`${snap.git.baseCommit}\`${snap.git.branch ? `, branch=\`${snap.git.branch}\`` : ""}, staged=${snap.git.staged.length}, unstaged=${snap.git.unstaged.length}, untracked=${snap.git.untracked.length}`,
        );
      }
      lines.push(
        `  - 지침: ${snap.instructions.length}개, 고정 입력: ${snap.inputs.length}개, 설정 Digest: \`${snap.contract.configDigest}\``,
      );
      for (const inp of snap.inputs) {
        lines.push(
          `  - 입력 \`${inp.name}\`: \`${inp.version.artifactId}/${inp.version.versionId}\``,
        );
      }
      if (snap.issues.length > 0) {
        for (const issue of snap.issues) {
          lines.push(
            `  - 입력 문제 [${issue.blocking ? "차단" : "주의"}] (${issue.kind}) ${issue.subject}: ${issue.detail}`,
          );
        }
      }
    }
  }

  lines.push("");
  lines.push(`## 검증 기록 (Validations: ${detail.validations.length})`);
  if (detail.validations.length === 0) {
    lines.push("- (없음)");
  } else {
    for (const job of detail.validations) {
      lines.push(
        `- \`${job.validationId}\` (${job.contract.kind}): **${job.status}**${job.verdict ? ` / verdict=${job.verdict}` : ""}${job.message ? ` — ${job.message}` : ""}`,
      );
      if (job.targets.length > 0) {
        lines.push(
          `  - 대상: ${job.targets.map((t) => `${t.artifactId}/${t.versionId}`).join(", ")}`,
        );
      }
      if (job.evidence && job.evidence.length > 0) {
        lines.push(
          `  - 근거 Artifact: ${job.evidence.map((e) => `${e.artifactId}/${e.versionId}`).join(", ")}`,
        );
      }
    }
  }

  lines.push("");
  lines.push(`## 승인 기록 (Approvals: ${detail.approvals.length})`);
  if (detail.approvals.length === 0) {
    lines.push("- (없음)");
  } else {
    for (const appr of detail.approvals) {
      const actor = appr.decidedBy
        ? appr.decidedBy.actor === "user"
          ? "사용자"
          : `마스터(${appr.decidedBy.masterRunId})`
        : "미결정";
      lines.push(
        `- \`${appr.approvalId}\` (${appr.kind}, ${appr.userOnly ? "사용자 전용" : "위임 가능"}): **${appr.state}**${appr.answer ? ` / answer=${appr.answer}` : ""}, 결정 주체=${actor}, policy=${appr.policyRevision}`,
      );
      if (appr.action) {
        lines.push(
          `  - 행위: ${appr.action.action} 대상=\`${appr.action.target}\` digest=\`${appr.action.argsDigest}\``,
        );
      }
      if (appr.expiresAt) {
        lines.push(`  - 만료: ${appr.expiresAt}`);
      }
    }
  }

  return lines.join("\n") + "\n";
}

export class TaskDocumentProvider implements vscode.TextDocumentContentProvider {
  private changed = new vscode.EventEmitter<vscode.Uri>();
  readonly onDidChange = this.changed.event;

  constructor(private readonly getClient: () => CoreClient | undefined) {}

  refresh(uri: vscode.Uri): void {
    this.changed.fire(uri);
  }

  async provideTextDocumentContent(uri: vscode.Uri): Promise<string> {
    const client = this.getClient();
    if (!client) {
      return "# Core 미연결\n\nTask 상세를 조회하려면 먼저 Core에 연결해 주세요.\n";
    }
    const params = new URLSearchParams(uri.query);
    const taskId = params.get("taskId");
    if (!taskId) {
      return "# 잘못된 Task URI\n\n조회할 Task ID가 없습니다.\n";
    }
    const detail = await client.inspectTask({ taskId });
    return formatTaskDetail(detail);
  }

  dispose(): void {
    this.changed.dispose();
  }
}

export class ArtifactDocumentProvider
  implements vscode.TextDocumentContentProvider
{
  private changed = new vscode.EventEmitter<vscode.Uri>();
  readonly onDidChange = this.changed.event;

  constructor(private readonly getClient: () => CoreClient | undefined) {}

  refresh(uri: vscode.Uri): void {
    this.changed.fire(uri);
  }

  async provideTextDocumentContent(uri: vscode.Uri): Promise<string> {
    const client = this.getClient();
    if (!client) {
      return "Core에 연결되어 있지 않습니다. 먼저 Core에 연결해 주세요.\n";
    }
    const desc = parseArtifactQuery(uri.query);
    if (!desc) {
      return "잘못된 Artifact URI입니다.\n";
    }
    const loaded = await readArtifactAll(client, {
      artifactId: desc.artifactId,
      versionId: desc.versionId,
    });
    return decodeArtifactText(loaded);
  }

  dispose(): void {
    this.changed.dispose();
  }
}

export function artifactPickLabel(art: ArtifactVersion): string {
  const diffMark = isDiffArtifact(art) ? " [Diff]" : "";
  return `${art.outputName}${diffMark} (${art.kind}, ${art.sizeBytes} bytes)`;
}
