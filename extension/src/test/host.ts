// Actual VS Code API and actual Phase 1 Core (API 1.0); no provider/model calls (Spec §19.5.8).
import * as vscode from "vscode";
import * as assert from "node:assert/strict";
import { writeFile } from "node:fs/promises";
import { CoreConnection, ConnectionState } from "../core";
import type { CoreClient } from "../client";
import type { RnStatusResult } from "../generated/ApiRnStatusResult";

export async function run(): Promise<void> {
  const results: string[] = [];
  const pids: number[] = [];
  const original = CoreConnection.prototype.emit;
  CoreConnection.prototype.emit = function (
    name: string | symbol,
    ...args: unknown[]
  ) {
    if (name === "started" && typeof args[0] === "number") pids.push(args[0]);
    return original.call(this, name, ...args);
  };
  let api:
    | {
        state: () => ConnectionState;
        rnStatus: () => RnStatusResult | undefined;
        client: () => CoreClient | undefined;
        disconnect: () => void;
      }
    | undefined;
  let completed = false;
  try {
    const extension = vscode.extensions.all.find(
      (item) => item.packageJSON.name === "telos-weaver",
    );
    assert.ok(extension);
    api = await extension.activate();
    assert.ok(api);
    assert.equal(api.state().phase, "disconnected");
    results.push("activation does not start Core");

    const commands = await vscode.commands.getCommands();
    for (const command of [
      "startCore",
      "connect",
      "disconnect",
      "refresh",
      "createPlan",
      "openPlan",
      "sendPlanMessage",
      "cancelPlan",
      "inspectTask",
      "cancelTask",
      "openArtifact",
      "listInterventions",
      "answerIntervention",
      "watchRun",
      "showOutput",
    ]) {
      assert.ok(
        commands.includes(`telosWeaver.${command}`),
        `missing command telosWeaver.${command}`,
      );
    }
    assert.ok(
      commands.includes("telos.rnSend"),
      "missing command telos.rnSend",
    );
    results.push("Phase 1 native commands (including telos.rnSend) registered");

    await vscode.workspace
      .getConfiguration("telosWeaver")
      .update(
        "corePath",
        process.env.TELOS_CORE_EXECUTABLE,
        vscode.ConfigurationTarget.Global,
      );
    await vscode.commands.executeCommand("telosWeaver.startCore");
    assert.equal(api.state().phase, "connected");
    assert.equal(api.state().hello?.protocolVersion, "1.0");
    assert.deepEqual(api.state().hello?.scope, { kind: "client" });
    assert.ok(
      ["ok", "degraded"].includes(api.state().health?.status ?? ""),
      `unexpected health status: ${api.state().health?.status}`,
    );
    assert.equal(pids.length, 1);
    results.push(
      `Start command authenticates to real Phase 1 Core (API 1.0, scope=client, health=${api.state().health?.status})`,
    );

    // Wait briefly for rn.status refresh after connect
    const rnDeadline = Date.now() + 3000;
    while (api.rnStatus() === undefined && Date.now() < rnDeadline) {
      await new Promise((r) => setTimeout(r, 20));
    }
    assert.equal(api.rnStatus()?.available, false);
    const client = api.client();
    assert.ok(client);
    await assert.rejects(
      client.inspectPlan({ planId: "plan-nonexistent" }),
      (e: { code?: string }) => e.code === "not_found",
    );
    await assert.rejects(
      client.request("tasks.tool", { tool: "list_tasks", input: {} }),
      (e: { code?: string }) => e.code === "forbidden",
    );
    results.push(
      "RN unavailable status, plans.inspect not_found, and tasks.tool forbidden verified without model calls",
    );

    const pid = pids[0]!;
    await vscode.commands.executeCommand("telosWeaver.disconnect");
    assert.equal(api.state().phase, "disconnected");
    assert.equal(api.state().health, undefined);
    assert.equal(api.state().hello, undefined);
    assert.equal(api.rnStatus(), undefined);
    results.push(
      "Disconnected public state has no current Health, RN status, or Core identity",
    );

    process.kill(pid, 0);
    await vscode.commands.executeCommand("telosWeaver.connect");
    assert.equal(api.state().phase, "connected");
    assert.ok(api.state().hello);
    assert.ok(api.state().health);
    assert.equal(pids.length, 1);
    results.push("Disconnect keeps Core alive; Connect reuses its PID");

    await vscode.commands.executeCommand("telosWeaver.refresh");
    await vscode.commands.executeCommand("telosWeaver.showOutput");

    // Dispose the extension's registered resources, as Extension Host unload does.
    api.disconnect();
    process.kill(pid, 0);
    results.push("UI detach retains Phase 1 Core; no model invocation occurred");

    await writeFile(
      process.env.TELOS_HOST_RESULTS!,
      JSON.stringify({ passed: true, checks: results, corePid: pid }, null, 2),
    );
    completed = true;
  } catch (error) {
    await writeFile(
      process.env.TELOS_HOST_RESULTS!,
      JSON.stringify(
        {
          passed: false,
          checks: results,
          failure: error instanceof Error ? error.message : "unknown",
        },
        null,
        2,
      ),
    );
    throw error;
  } finally {
    api?.disconnect();
    CoreConnection.prototype.emit = original;
    if (!completed) {
      for (const pid of pids) {
        try {
          process.kill(pid);
        } catch {}
      }
    }
  }
}
