import { spawn, spawnSync } from "node:child_process";
import fs from "node:fs";
import net from "node:net";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { afterEach, describe, expect, it, vi } from "vitest";
import { BackendTransportError } from "../cli/lib/backend-transport.mjs";
import { checkpointCursor, loadCursor } from "../cli/lib/orchestration-client.mjs";
import { orchestrationFailureDetail } from "../cli/lib/orchestration-failure.mjs";
import { writeCheckpoint } from "../cli/lib/orchestration-lifecycle.mjs";
import { runOrchestrationInvokeFromCli } from "../cli/lib/orchestration-command.mjs";
import { handleMcpRequest } from "../cli/lib/orchestration-mcp-server.mjs";
import {
  resolveOrchestrationToolReceipt,
  runOrchestrationToolFromCli,
} from "../cli/lib/orchestration-tool-command.mjs";

const cliPath = fileURLToPath(new URL("../cli/dure.mjs", import.meta.url));
const roots = [];

afterEach(() => {
  for (const root of roots.splice(0)) fs.rmSync(root, { force: true, recursive: true });
});

function fixtureRoot() {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-orch-tool-"));
  roots.push(root);
  return root;
}

function installReceipt(directory, provider) {
  const installRoot = path.join(directory, `.${provider}`, "dure", "orchestration");
  fs.mkdirSync(installRoot, { recursive: true });
  const receiptPath = path.join(installRoot, "install-receipt.json");
  fs.writeFileSync(receiptPath, JSON.stringify({
    schemaVersion: 1, provider, version: "fixture-v1", digest: "a".repeat(64),
    channel: "test", capabilities: ["event_cursor_v1"],
  }));
  return receiptPath;
}

function sessionFixture() {
  const root = fixtureRoot();
  const home = path.join(root, "home");
  const workspace = path.join(root, "workspace");
  fs.mkdirSync(workspace, { recursive: true });
  const checkpointPath = path.join(root, "cursors", "endpoint-worker.json");
  const environment = {
    CLAUDECODE: "1",
    DURE_HOME: path.join(root, "dure-home"),
    DURE_BACKEND_PROFILE: "local",
    DURE_ORCHESTRATION_CHECKPOINT: checkpointPath,
    HMUX_SESSION_ID: "worker-session", HMUX_WORKSPACE_ID: "runtime-workspace",
    HMUX_RUNNER_PRINCIPAL: "runner-principal", HMUX_RUNNER_INSTANCE: "runner-instance",
    HMUX_CHANNEL_EPOCH: "2", HMUX_HOST_INSTANCE_ID: "host-instance",
    HMUX_TERMINAL_EPOCH: "terminal-epoch",
  };
  const context = {
    schemaVersion: 1,
    target: {
      authority: { workspaceId: "runtime-workspace" },
      runId: "run-1", taskId: "task-1", dispatchId: "dispatch-1", generation: 1,
    },
    participant: "participant-worker",
    deliveryCapability: "capability-delivery",
    acknowledgementCapability: "capability-acknowledgement",
    endpointFence: {
      endpointRef: "endpoint-worker", sessionIdentity: "session-identity", generation: 1,
      deliveryCapability: "capability-delivery", acknowledgementCapability: "capability-acknowledgement",
    },
  };
  return { home, workspace, checkpointPath, environment, context };
}

describe("dure orchestration tool", () => {
  it("acknowledges Events and advances the cursor checkpoint like the MCP tool", async () => {
    const session = sessionFixture();
    const receiptPath = installReceipt(session.home, "claude");
    const request = vi.fn(async (_endpoint, operation) => {
      if (operation.method === "dispatch.context.get") {
        expect(operation.body.session).toMatchObject({ sessionId: "worker-session", providerId: "claude" });
        return { receipt: session.context };
      }
      expect(operation.method).toBe("events.read");
      expect(operation.body.acknowledgement).toEqual({
        through: 7, idempotencyKey: "ack-7", acknowledgementCapability: "capability-acknowledgement",
      });
      return {
        apiVersion: "dure.orchestration/v1", method: "events.read",
        receipt: {
          events: [], deliveries: [], nextCursor: 7,
          acknowledgement: { through: 7, delivery: { eventCursor: 7, state: "acknowledged", receiptId: "delivery-7" } },
        },
      };
    });
    const handle = vi.fn((message, environment, dependencies) =>
      handleMcpRequest(message, environment, { ...dependencies, request }));
    const output = [];

    const { value } = await runOrchestrationToolFromCli({
      arguments_: ["orchestration_events_read", JSON.stringify({ acknowledgement: { through: 7, idempotencyKey: "ack-7" } })],
      environment: session.environment, homeDirectory: session.home, workspaceRoot: session.workspace,
      json: true, output: (source) => output.push(source), handle,
    });

    expect(handle).toHaveBeenLastCalledWith(expect.anything(), session.environment, { receiptPath });
    expect(value.receipt.nextCursor).toBe(7);
    expect(JSON.parse(output.join(""))).toEqual(value);
    expect(loadCursor(session.checkpointPath)).toBe(7);
    expect(request.mock.calls.map(([, operation]) => operation.method)).toEqual(["dispatch.context.get", "events.read"]);
  });

  it("refuses acknowledging a cursor behind the local checkpoint as terminal before reading", async () => {
    const session = sessionFixture();
    installReceipt(session.home, "claude");
    checkpointCursor(session.checkpointPath, 9, "delivery-9");
    const request = vi.fn(async (_endpoint, operation) => {
      expect(operation.method).toBe("dispatch.context.get");
      return { receipt: session.context };
    });
    const handle = vi.fn((message, environment, dependencies) =>
      handleMcpRequest(message, environment, { ...dependencies, request }));

    await expect(runOrchestrationToolFromCli({
      arguments_: ["orchestration_events_read", JSON.stringify({ acknowledgement: { through: 4, idempotencyKey: "ack-4" } })],
      environment: session.environment, homeDirectory: session.home, workspaceRoot: session.workspace,
      json: true, output: () => {}, handle,
    })).rejects.toMatchObject({
      code: "orchestration_request_invalid",
      field: "acknowledgement.through",
      disposition: "terminal",
      message: expect.stringMatching(/acknowledgement\.through \(4\) is behind the acknowledged checkpoint \(9\)/),
    });
    expect(loadCursor(session.checkpointPath)).toBe(9);
    expect(request.mock.calls.map(([, operation]) => operation.method)).toEqual(["dispatch.context.get"]);
  });

  it("passes the MCP tool's arguments unchanged and prints its notices separately", async () => {
    const session = sessionFixture();
    installReceipt(session.home, "claude");
    const body = { schemaVersion: 1, authority: { workspaceId: "w" }, interactionId: "message-1",
      participant: "author", readCapability: "capability-interaction" };
    const handle = vi.fn(async (message) => {
      if (message.method === "tools/list") return handleMcpRequest(message);
      expect(message.params).toEqual({ name: "orchestration_interaction_get", arguments: { body } });
      return { content: [{ type: "text", text: JSON.stringify({ receipt: { id: "message-1" } }) },
        { type: "text", text: "identity refreshed" }] };
    });
    const output = [];
    const notices = [];

    await runOrchestrationToolFromCli({
      arguments_: ["orchestration_interaction_get", JSON.stringify({ body })],
      environment: session.environment, homeDirectory: session.home, workspaceRoot: session.workspace,
      output: (source) => output.push(source), notice: (source) => notices.push(source), handle,
    });

    expect(JSON.parse(output.join(""))).toEqual({ receipt: { id: "message-1" } });
    expect(notices).toEqual(["identity refreshed\n"]);
  });

  it("refuses unknown tools and non-object arguments before contacting the backend", async () => {
    const session = sessionFixture();
    installReceipt(session.home, "claude");
    const options = { environment: session.environment, homeDirectory: session.home,
      workspaceRoot: session.workspace, output: () => {} };
    await expect(runOrchestrationToolFromCli({ ...options, arguments_: ["interaction.get", "{}"] }))
      .rejects.toMatchObject({ code: "orchestration_tool_unknown", message: expect.stringContaining("orchestration_events_read") });
    await expect(runOrchestrationToolFromCli({ ...options, arguments_: ["orchestration_events_read", "[]"] }))
      .rejects.toMatchObject({ code: "orchestration_tool_arguments_invalid" });
    await expect(runOrchestrationToolFromCli({ ...options, arguments_: [] }))
      .rejects.toMatchObject({ code: "orchestration_usage_invalid" });
  });

  it("selects the receipt of the provider this shell runs under, nearest scope first", () => {
    const session = sessionFixture();
    const globalClaude = installReceipt(session.home, "claude");
    const globalCodex = installReceipt(session.home, "codex");
    const resolve = (provider, environment = {}) => resolveOrchestrationToolReceipt({
      provider, environment, homeDirectory: session.home, workspaceRoot: session.workspace,
    });

    expect(resolve(undefined, { CLAUDECODE: "1" })).toEqual({ provider: "claude", receiptPath: globalClaude });
    expect(resolve("codex")).toEqual({ provider: "codex", receiptPath: globalCodex });
    expect(() => resolve(undefined)).toThrow(expect.objectContaining({ code: "orchestration_tool_provider_ambiguous" }));
    expect(() => resolve("gemini")).toThrow(expect.objectContaining({ code: "orchestration_tool_provider_invalid" }));

    const workspaceClaude = installReceipt(session.workspace, "claude");
    expect(resolve("claude")).toEqual({ provider: "claude", receiptPath: workspaceClaude });
    fs.rmSync(globalCodex);
    expect(resolve(undefined)).toEqual({ provider: "claude", receiptPath: workspaceClaude });
  });

  it.each(["antigravity", "cursor"])("uses the receipt a %s launch carries, without an install", async (provider) => {
    const session = sessionFixture();
    installReceipt(session.home, "claude");
    installReceipt(session.home, "codex");
    const variable = `DURE_${provider.toUpperCase()}_ORCHESTRATION`;
    const integrationReceipt = {
      schemaVersion: 1, provider, version: "fixture-v1", digest: "b".repeat(64),
      channel: "test", capabilities: ["event_cursor_v1"],
    };
    const launch = { [variable]: JSON.stringify({ schemaVersion: 1, receipt: integrationReceipt,
      mcp: { command: "/fixture/node", args: [] }, lifecycle: { command: "/fixture/node", args: [] } }) };
    const resolve = (provider, environment) => resolveOrchestrationToolReceipt({
      provider, environment, homeDirectory: session.home, workspaceRoot: session.workspace,
    });
    expect(resolve(undefined, launch)).toEqual({ provider, integrationReceipt });
    expect(resolve(provider, launch)).toEqual({ provider, integrationReceipt });
    if (provider === "antigravity") {
      const v2Launch = { DURE_ANTIGRAVITY_ORCHESTRATION_V2: launch[variable] };
      expect(resolve(undefined, v2Launch)).toEqual({ provider, integrationReceipt });
      expect(resolve(provider, v2Launch)).toEqual({ provider, integrationReceipt });
      // A nested older v1 launch takes precedence over an inherited v2 variable.
      const v1Receipt = { ...integrationReceipt, version: "fixture-v0" };
      const nested = {
        ...v2Launch,
        DURE_ANTIGRAVITY_ORCHESTRATION: JSON.stringify({
          schemaVersion: 1, receipt: v1Receipt,
          mcp: { command: "/fixture/node", args: [] }, lifecycle: { command: "/fixture/node", args: [] },
        }),
      };
      expect(resolve(provider, nested)).toEqual({ provider, integrationReceipt: v1Receipt });
    }
    // An explicit installed provider, or Claude Code's own shell, still reads its install.
    expect(resolve("codex", launch).provider).toBe("codex");
    expect(resolve(undefined, { ...launch, CLAUDECODE: "1" }).provider).toBe("claude");
    expect(() => resolve(provider, {})).toThrow(expect.objectContaining({ code: "orchestration_integration_missing" }));
    // An older channel's launch inherits the variable but has no inbox.
    const older = { ...launch, [`DURE_${provider.toUpperCase()}_HOOK_PATH`]: "/older/channel/hook.mjs" };
    expect(() => resolve(provider, older)).toThrow(expect.objectContaining({ code: "orchestration_integration_missing" }));
    expect(() => resolve(undefined, older)).toThrow(expect.objectContaining({ code: "orchestration_tool_provider_ambiguous" }));
    expect(() => resolve(undefined, { [variable]: "not json" }))
      .toThrow(expect.objectContaining({ code: "orchestration_tool_provider_ambiguous" }));

    // The MCP handler gets that receipt, so the Session enrolls as the selected provider.
    const request = vi.fn(async (_endpoint, operation) => {
      expect(operation.body.session).toMatchObject({ sessionId: "worker-session", providerId: provider });
      return { receipt: session.context };
    });
    const handle = vi.fn((message, environment, dependencies) =>
      handleMcpRequest(message, environment, { ...dependencies, request }));
    const environment = { ...session.environment, CLAUDECODE: undefined, ...launch };
    await runOrchestrationToolFromCli({
      arguments_: ["orchestration_context_get_current"], environment,
      homeDirectory: session.home, workspaceRoot: session.workspace, output: () => {}, handle,
    });
    expect(handle).toHaveBeenLastCalledWith(expect.anything(), environment, { integrationReceipt });
    expect(request).toHaveBeenCalledTimes(1);
  });

  it("keeps a newer checkpoint when another reader advances it during events.read (#5502)", async () => {
    const session = sessionFixture();
    installReceipt(session.home, "claude");
    checkpointCursor(session.checkpointPath, 5, "delivery-5");
    const request = vi.fn(async (_endpoint, operation) => {
      if (operation.method === "dispatch.context.get") return { receipt: session.context };
      // Simulate another concurrent reader acknowledging a later cursor mid-flight.
      checkpointCursor(session.checkpointPath, 8, "delivery-8");
      return {
        apiVersion: "dure.orchestration/v1", method: "events.read",
        receipt: {
          events: [], deliveries: [], nextCursor: 7,
          acknowledgement: { through: 7, delivery: { eventCursor: 7, state: "acknowledged", receiptId: "delivery-7" } },
        },
      };
    });
    const handle = (message, environment, dependencies) =>
      handleMcpRequest(message, environment, { ...dependencies, request });
    const output = [];

    const { value, isError } = await runOrchestrationToolFromCli({
      arguments_: ["orchestration_events_read", JSON.stringify({
        compact: true, includeInteractions: true, limit: 10,
        acknowledgement: { through: 7, idempotencyKey: "ack-7" },
      })],
      environment: session.environment, homeDirectory: session.home, workspaceRoot: session.workspace,
      json: true, output: (source) => output.push(source), handle,
    });

    expect(isError).toBe(false);
    expect(JSON.parse(output.join(""))).toEqual(value);
    expect(value.receipt.acknowledgement).toMatchObject({ through: 7 });
    expect(loadCursor(session.checkpointPath)).toBe(8);

    // Unsafe symlink or corrupt checkpoint files are still rejected, never swallowed.
    if (process.platform !== "win32") {
      const linkPath = path.join(path.dirname(session.checkpointPath), "symlink.json");
      fs.symlinkSync(session.checkpointPath, linkPath);
      expect(() => writeCheckpoint({ path: linkPath }, 1, "delivery-1"))
        .toThrow(/unsafe orchestration cursor checkpoint/u);
    }
    const corruptPath = path.join(path.dirname(session.checkpointPath), "corrupt.json");
    fs.writeFileSync(corruptPath, "{not-json");
    expect(() => writeCheckpoint({ path: corruptPath }, 1, "delivery-1")).toThrow();
  });

  it("gives clear guidance for transient store-busy, deadline, and empty-response failures (#5502)", async () => {
    const busy = orchestrationFailureDetail(new BackendTransportError("backend_transport_remote_error", {
      details: { code: "orchestration_store_unavailable", reasonCode: "adapter_busy", disposition: "retry_same" },
    }));
    expect(busy).toMatchObject({
      remoteCode: "orchestration_store_unavailable",
      reasonCode: "adapter_busy",
      disposition: "retry_same",
      message: expect.stringMatching(/orchestration store was busy with concurrent writes.*same idempotency key/u),
    });

    // Terminal dispositions must not receive contradictory retry guidance.
    const terminalBusy = orchestrationFailureDetail(new BackendTransportError("backend_transport_remote_error", {
      details: { code: "orchestration_store_unavailable", reasonCode: "adapter_busy", disposition: "terminal" },
    }));
    expect(terminalBusy.message).not.toMatch(/Retry the same request/u);

    const deadline = orchestrationFailureDetail(new BackendTransportError("backend_transport_remote_error", {
      details: { code: "backend_request_deadline_exceeded", disposition: "retry_same" },
    }));
    expect(deadline).toMatchObject({
      remoteCode: "backend_request_deadline_exceeded",
      disposition: "retry_same",
      message: expect.stringMatching(/response deadline while busy/u),
    });

    const emptyError = new BackendTransportError("backend_transport_malformed_response", {
      details: { reasonCode: "empty_response" },
    });
    const empty = orchestrationFailureDetail(emptyError);
    expect(empty).toMatchObject({
      code: "backend_transport_malformed_response",
      reasonCode: "empty_response",
      message: expect.stringMatching(/closed the connection without returning a response/u),
    });

    // MCP callers also see the clear empty-response guidance instead of bare malformed text.
    const session = sessionFixture();
    const receiptPath = installReceipt(session.home, "claude");
    await expect(handleMcpRequest(
      { jsonrpc: "2.0", id: 1, method: "tools/call", params: { name: "orchestration_events_read", arguments: {} } },
      session.environment,
      { receiptPath, request: async () => { throw emptyError; } },
    )).rejects.toMatchObject({
      message: expect.stringMatching(/^backend_transport_malformed_response: empty_response: .*without returning a response/u),
      cause: emptyError,
    });
  });

  it.skipIf(process.platform === "win32")("recovers from transient adapter_busy and empty local socket replies over the real CLI (#5502)", async () => {
    const session = sessionFixture();
    installReceipt(session.home, "claude");
    fs.mkdirSync(session.environment.DURE_HOME, { recursive: true, mode: 0o700 });
    const sockDir = fs.mkdtempSync(path.join("/tmp", "dure5502-"));
    roots.push(sockDir);
    const sockPath = path.join(sockDir, "b.sock");
    const generation = "gen-cli-5502";
    fs.writeFileSync(path.join(session.environment.DURE_HOME, "backend-profiles.json"), JSON.stringify({
      schemaVersion: 1, kind: "dure.backend_profiles",
      profiles: [{
        id: "local", default: true,
        transport: { kind: "local", endpoint: { kind: "unix_socket", path: sockPath } },
        auth: { kind: "peer" }, trust: { kind: "local_peer" },
        expected: {
          backendId: "dure-local", generation,
          protocol: { minimum: { major: 1, minor: 0 }, maximum: { major: 1, minor: 0 } },
          capabilities: ["orchestration.invoke"],
        },
        deadlineMs: 10_000,
      }],
    }), { mode: 0o600 });

    let mode = "adapter_busy";
    let calls = 0;
    const server = net.createServer((socket) => {
      let buffer = "";
      socket.on("data", (chunk) => {
        buffer += chunk.toString("utf8");
        if (!buffer.includes("\n")) return;
        const request = JSON.parse(buffer.trim());
        calls += 1;
        const backend = {
          id: "dure-local", generation, protocol: { major: 1, minor: 0 },
          capabilities: ["orchestration.invoke"], observedAtMs: Date.now(),
        };
        if (request.body.method === "dispatch.context.get") {
          if (mode === "empty_socket" && calls === 1) {
            socket.end();
            return;
          }
          socket.end(JSON.stringify({
            schemaVersion: 1, apiVersion: "dure.backend-transport/v1", kind: "dure.backend.response",
            requestId: request.requestId, backend,
            result: { schemaVersion: 1, apiVersion: "dure.orchestration/v1", method: "dispatch.context.get", receipt: session.context },
          }));
          return;
        }
        if (mode === "adapter_busy" && calls === 2) {
          socket.end(JSON.stringify({
            schemaVersion: 1, apiVersion: "dure.backend-transport/v1", kind: "dure.backend.error",
            requestId: request.requestId, backend,
            error: {
              code: "orchestration_store_unavailable",
              message: "orchestration service rejected the operation",
              details: { reasonCode: "adapter_busy", disposition: "retry_same" },
            },
          }));
          return;
        }
        socket.end(JSON.stringify({
          schemaVersion: 1, apiVersion: "dure.backend-transport/v1", kind: "dure.backend.response",
          requestId: request.requestId, backend,
          result: {
            schemaVersion: 1, apiVersion: "dure.orchestration/v1", method: "events.read",
            receipt: { events: [], deliveries: [], nextCursor: 5 },
          },
        }));
      });
    });

    await new Promise((resolve) => server.listen(sockPath, resolve));
    try {
      fs.chmodSync(sockPath, 0o600);
      const cleanEnv = Object.fromEntries(
        Object.entries(process.env).filter(([key]) => !/^(?:DURE|HEBBIAN|HMUX)_/u.test(key)),
      );
      const childEnv = { ...cleanEnv, ...session.environment, HOME: session.home, DURE_APP_CHANNEL: "stable" };
      const run = () => new Promise((resolve) => {
        const child = spawn(process.execPath, [
          cliPath, "orchestration", "tool", "orchestration_events_read",
          JSON.stringify({ compact: true, includeInteractions: true, limit: 10 }), "--json",
        ], {
          cwd: session.workspace,
          env: childEnv,
        });
        let stdout = "";
        let stderr = "";
        child.stdout.on("data", (chunk) => { stdout += chunk.toString("utf8"); });
        child.stderr.on("data", (chunk) => { stderr += chunk.toString("utf8"); });
        child.on("close", (code) => resolve({ code, stdout, stderr }));
      });
      const busyResult = await run();
      expect(busyResult.code, busyResult.stderr).toBe(0);
      expect(JSON.parse(busyResult.stdout)).toEqual({ receipt: { events: [], nextCursor: 5 }, interactions: [] });
      expect(busyResult.stderr).toBe("");
      expect(calls).toBe(3);

      mode = "empty_socket";
      calls = 0;
      const emptyResult = await run();
      expect(emptyResult.code, emptyResult.stderr).toBe(0);
      expect(JSON.parse(emptyResult.stdout)).toEqual({ receipt: { events: [], nextCursor: 5 }, interactions: [] });
      expect(emptyResult.stderr).toBe("");
      expect(calls).toBe(3);
    } finally {
      await new Promise((resolve) => server.close(resolve));
    }
  });
});

describe("dure orchestration invoke with an MCP tool name", () => {
  it("names the tool command and the equivalent method without contacting the backend", async () => {
    const request = vi.fn();
    const prepareBackendProfile = vi.fn();
    await expect(runOrchestrationInvokeFromCli({
      arguments_: ["orchestration_interaction_get", "{}"], environment: {}, output: () => {},
      request, prepareBackendProfile,
    })).rejects.toMatchObject({
      code: "orchestration_method_unsupported",
      message: expect.stringMatching(
        /dure orchestration tool orchestration_interaction_get .*dure orchestration invoke interaction\.get /u),
    });
    await expect(runOrchestrationInvokeFromCli({
      arguments_: ["orchestration_events_read", "{}"], environment: {}, output: () => {}, request,
    })).rejects.toMatchObject({
      message: expect.stringMatching(/dure orchestration tool orchestration_events_read '<arguments-json>'$/u),
    });
    expect(request).not.toHaveBeenCalled();
    expect(prepareBackendProfile).not.toHaveBeenCalled();
  });

  it("reports the hint from the CLI and exits 2", () => {
    const root = fixtureRoot();
    const result = spawnSync(process.execPath, [
      cliPath, "orchestration", "invoke", "orchestration_interaction_get", "{}", "--json",
    ], { encoding: "utf8", env: { ...process.env, DURE_APP_CHANNEL: "stable", DURE_HOME: root, HOME: root } });

    expect(result.status).toBe(2);
    const { error } = JSON.parse(result.stderr);
    expect(error.code).toBe("orchestration_method_unsupported");
    expect(error.message).toContain("dure orchestration tool orchestration_interaction_get");
  });

  it("routes the tool subcommand through the CLI and reports a missing integration", () => {
    const root = fixtureRoot();
    const result = spawnSync(process.execPath, [
      cliPath, "orchestration", "tool", "orchestration_context_get_current", "--provider", "codex", "--json",
    ], { cwd: root, encoding: "utf8", env: { ...process.env, DURE_APP_CHANNEL: "stable", DURE_HOME: root, HOME: root } });

    expect(result.status).toBe(2);
    expect(JSON.parse(result.stderr).error.code).toBe("orchestration_integration_missing");
  });
});

it("explains a workflow command refusal without changing the receipt", async () => {
  const state = { kind: "failed", code: "command_git_for_windows_missing" };
  const response = { receipt: { task: { state } } };
  const output = vi.fn();
  const result = await runOrchestrationInvokeFromCli({
    arguments_: ["workflow.graph.inspect", "{}"], environment: {}, output, request: async () => response,
  });
  expect(result).toBe(response);
  expect(JSON.parse(output.mock.calls[0][0])).toEqual({
    ...response, message: "Git for Windows is missing, so install it to run this command.",
  });
});
