import { spawn } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { afterEach, describe, expect, it } from "vitest";
import { remoteCloudSession } from "../cli/lib/contracts/remote-cloud.mjs";
import { claudeCloudSession } from "../cli/lib/contracts/claude-cloud.mjs";
import { handleMcpRequest } from "../cli/lib/orchestration-mcp-server.mjs";
import { installRemoteBackendFixture } from "./lib/dure-cli-ssh-fixture.mjs";
import { writeRegistry } from "./lib/dure-session-test-fixture.mjs";

const cliPath = fileURLToPath(new URL("../cli/dure.mjs", import.meta.url));
const temporaryRoots = [];
const servers = [];

afterEach(async () => {
  await Promise.all(
    servers.splice(0).map(
      (server) => new Promise((resolve) => server.close(resolve)),
    ),
  );
  for (const root of temporaryRoots.splice(0)) {
    rmSync(root, { recursive: true, force: true });
  }
});

function runCli(args, environment) {
  return new Promise((resolve) => {
    const child = spawn(process.execPath, [cliPath, ...args], {
      env: environment,
      stdio: ["ignore", "pipe", "pipe"],
    });
    let stdout = "";
    let stderr = "";
    child.stdout.on("data", (chunk) => {
      stdout += chunk;
    });
    child.stderr.on("data", (chunk) => {
      stderr += chunk;
    });
    child.on("close", (code) => resolve({ code, stdout, stderr }));
  });
}

async function nativeFixture(provider = "codex") {
  const requests = [];
  const server = createServer((request, response) => {
    let source = "";
    request.setEncoding("utf8");
    request.on("data", (chunk) => {
      source += chunk;
    });
    request.on("end", () => {
      requests.push({
        url: request.url,
        authorization: request.headers.authorization,
        body: JSON.parse(source),
      });
      response.writeHead(200, { "Content-Type": "application/json" });
      response.end(
        JSON.stringify({
          ok: true,
          transcript: {
            schemaVersion: 1,
            provider,
            conversationId: "conversation-exact",
            historyComplete: true,
            entries: [
              { role: "user", text: "x".repeat(1024 * 1024 + 1) },
              { role: "user", text: "first" },
              { role: "agent", text: "second" },
              { role: "user", text: "third" },
            ],
          },
        }),
      );
    });
  });
  servers.push(server);
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  const address = server.address();
  if (!address || typeof address === "string") throw new Error("missing port");

  const root = mkdtempSync(join(tmpdir(), "dure-native-transcript-"));
  temporaryRoots.push(root);
  mkdirSync(root, { recursive: true });
  writeFileSync(
    join(root, "agents.json"),
    JSON.stringify({
      agents: [
        {
          id: "agent-native",
          name: "native",
          provider,
          project: "project",
          sessionId: "session-1",
          sessionKind: "pty",
          runtimeBinding: {
            runtime: "hmux_managed_v1",
            source: "local",
            conversationIdentity: {
              providerId: provider,
              conversationId: "conversation-exact",
            },
          },
        },
      ],
    }),
  );
  writeFileSync(
    join(root, "server.json"),
    JSON.stringify({
      port: address.port,
      token: "control-token",
      capabilities: ["provider_transcript.read_v1"],
    }),
  );
  const environment = { ...process.env, DURE_HOME: root };
  delete environment.DURE_APP_CHANNEL;
  delete environment.HEBBIAN_APP_CHANNEL;
  return {
    requests,
    environment,
    server,
    port: address.port,
  };
}

describe("dure transcript", () => {
  it("identifies a refused local API connection through the CLI and MCP", async () => {
    const fixture = await nativeFixture();
    await new Promise((resolve) => fixture.server.close(resolve));

    const cli = await runCli(
      ["transcript", "agent-native", "-n", "1", "--json"],
      fixture.environment,
    );
    const mcp = await handleMcpRequest(
      {
        jsonrpc: "2.0",
        method: "tools/call",
        params: { name: "app_observe", arguments: {} },
      },
      fixture.environment,
    );

    expect(cli.code).not.toBe(0);
    expect(cli.stdout).toBe("");
    expect(mcp.isError).toBe(true);
    expect(mcp.structuredContent.error.code).toBe("client_request_failed");
    for (const message of [cli.stderr, mcp.structuredContent.error.message]) {
      expect(message).toContain("ECONNREFUSED");
      expect(message).toContain(`127.0.0.1:${fixture.port}`);
      expect(message).toContain("Dure app is running");
      expect(message).not.toContain("control-token");
    }
    expect(fixture.requests).toEqual([]);
  });

  it.each(["codex", "antigravity"])("exports the exact native %s conversation with shared selection", async (provider) => {
    const fixture = await nativeFixture(provider);

    const result = await runCli(
      ["transcript", "agent-native", "-n", "2", "--json"],
      fixture.environment,
    );

    expect(result).toMatchObject({ code: 0, stderr: "" });
    const transcript = JSON.parse(result.stdout);
    expect(transcript.entries.map((entry) => entry.text)).toEqual([
      "second",
      "third",
    ]);
    expect(transcript.binding.source).toEqual({
      kind: "provider_transcript",
      conversationId: "conversation-exact",
    });
    expect(fixture.requests).toEqual([
      {
        url: "/transcript",
        authorization: "Bearer control-token",
        body: {
          provider,
          conversationId: "conversation-exact",
        },
      },
    ]);
  });

  it("shows help text with --help flag", async () => {
    const root = mkdtempSync(join(tmpdir(), "dure-transcript-help-"));
    temporaryRoots.push(root);
    const environment = { ...process.env, DURE_HOME: root };
    delete environment.DURE_APP_CHANNEL;
    delete environment.HEBBIAN_APP_CHANNEL;

    const result = await runCli(["transcript", "--help"], environment);

    expect(result.code).toBe(0);
    expect(result.stdout).toContain("dure transcript — copy-ready canonical conversation transcript");
    expect(result.stdout).toContain("Usage:");
    expect(result.stdout).toContain("--workspace ID");
    expect(result.stderr).toBe("");
  });

  it("shows help text with help transcript", async () => {
    const root = mkdtempSync(join(tmpdir(), "dure-transcript-help-"));
    temporaryRoots.push(root);
    const environment = { ...process.env, DURE_HOME: root };
    delete environment.DURE_APP_CHANNEL;
    delete environment.HEBBIAN_APP_CHANNEL;

    const result = await runCli(["help", "transcript"], environment);

    expect(result.code).toBe(0);
    expect(result.stdout).toContain("dure transcript — copy-ready canonical conversation transcript");
    expect(result.stdout).toContain("Usage:");
  });

  it("does not treat --help after -- as help request", async () => {
    const root = mkdtempSync(join(tmpdir(), "dure-transcript-help-"));
    temporaryRoots.push(root);
    const environment = { ...process.env, DURE_HOME: root };
    delete environment.DURE_APP_CHANNEL;
    delete environment.HEBBIAN_APP_CHANNEL;

    const result = await runCli(["transcript", "agent-name", "--", "--help"], environment);

    // Should not show help text (the full help output); instead shows usage validation error
    // because extra arguments after -- trigger validation failure
    expect(result.code).not.toBe(0);
    expect(result.stdout).not.toContain("dure transcript — copy-ready canonical conversation transcript");
    expect(result.stderr).toContain("Usage: dure transcript");
  });

  it("reports ambiguous agent names with workspace information", async () => {
    const root = mkdtempSync(join(tmpdir(), "dure-transcript-ambiguous-"));
    temporaryRoots.push(root);
    mkdirSync(root, { recursive: true });
    writeRegistry(root, [
      {
        id: "agent-1",
        name: "claude-1",
        displayName: "claude-1",
        project: "my-project",
        provider: "claude",
        sessionId: "session-1",
        runtimeBinding: {
          runtime: "hmux_managed_v1",
          source: "local",
          hostId: "local",
          sessionId: "session-1",
          workspaceId: "workspace-alpha",
        },
        interactionProfile: {
          kind: "structured_protocol",
          backendProfileId: "local",
          interactionSessionId: "interaction-1",
        },
      },
      {
        id: "agent-2",
        name: "claude-1",
        displayName: "claude-1",
        project: "my-project",
        provider: "claude",
        sessionId: "session-2",
        runtimeBinding: {
          runtime: "hmux_managed_v1",
          source: "local",
          hostId: "local",
          sessionId: "session-2",
          workspaceId: "workspace-beta",
        },
        interactionProfile: {
          kind: "structured_protocol",
          backendProfileId: "local",
          interactionSessionId: "interaction-2",
        },
      },
    ]);
    const environment = { ...process.env, DURE_HOME: root };
    delete environment.DURE_APP_CHANNEL;
    delete environment.HEBBIAN_APP_CHANNEL;

    const result = await runCli(["transcript", "claude-1"], environment);

    expect(result.code).not.toBe(0);
    expect(result.stderr).toContain("'claude-1' matches multiple Agents");
    expect(result.stderr).toContain("workspace=workspace-alpha");
    expect(result.stderr).toContain("workspace=workspace-beta");
    expect(result.stderr).toContain("--workspace ID");
  });

  it("disambiguates agents with --workspace", async () => {
    const root = mkdtempSync(join(tmpdir(), "dure-transcript-workspace-"));
    temporaryRoots.push(root);
    mkdirSync(root, { recursive: true });
    writeRegistry(root, [
      {
        id: "agent-1",
        name: "claude-1",
        displayName: "claude-1",
        project: "my-project",
        provider: "claude",
        sessionId: "session-1",
        runtimeBinding: {
          runtime: "hmux_managed_v1",
          source: "local",
          hostId: "local",
          sessionId: "session-1",
          workspaceId: "workspace-alpha",
        },
        interactionProfile: {
          kind: "structured_protocol",
          backendProfileId: "local",
          interactionSessionId: "interaction-1",
        },
      },
      {
        id: "agent-2",
        name: "claude-1",
        displayName: "claude-1",
        project: "my-project",
        provider: "claude",
        sessionId: "session-2",
        runtimeBinding: {
          runtime: "hmux_managed_v1",
          source: "local",
          hostId: "local",
          sessionId: "session-2",
          workspaceId: "workspace-beta",
        },
        interactionProfile: {
          kind: "structured_protocol",
          backendProfileId: "local",
          interactionSessionId: "interaction-2",
        },
      },
    ]);
    const environment = { ...process.env, DURE_HOME: root };
    delete environment.DURE_APP_CHANNEL;
    delete environment.HEBBIAN_APP_CHANNEL;

    const result = await runCli(
      ["transcript", "claude-1", "--workspace", "workspace-alpha"],
      environment,
    );

    // Should not complain about ambiguity, will fail with backend error instead
    expect(result.stderr).not.toContain("matches multiple Agents");
  });

  it("shows clear error when --workspace filters to zero matches", async () => {
    const root = mkdtempSync(join(tmpdir(), "dure-transcript-no-match-"));
    temporaryRoots.push(root);
    mkdirSync(root, { recursive: true });
    writeRegistry(root, [
      {
        id: "agent-1",
        name: "claude-1",
        displayName: "claude-1",
        project: "my-project",
        provider: "claude",
        sessionId: "session-1",
        runtimeBinding: {
          runtime: "hmux_managed_v1",
          source: "local",
          hostId: "local",
          sessionId: "session-1",
          workspaceId: "workspace-alpha",
        },
        interactionProfile: {
          kind: "structured_protocol",
          backendProfileId: "local",
          interactionSessionId: "interaction-1",
        },
      },
    ]);
    const environment = { ...process.env, DURE_HOME: root };
    delete environment.DURE_APP_CHANNEL;
    delete environment.HEBBIAN_APP_CHANNEL;

    const result = await runCli(
      ["transcript", "claude-1", "--workspace", "workspace-wrong"],
      environment,
    );

    expect(result.code).not.toBe(0);
    expect(result.stderr).toContain("No agent 'claude-1' found in workspace 'workspace-wrong'");
    expect(result.stderr).toContain("Found 1 agent(s) with that name in other workspaces");
    expect(result.stderr).toContain("workspace=workspace-alpha");
    expect(result.stderr).not.toContain("invalid");
  });
});

const REMOTE_CAPABILITIES = [
  "agent_spawn.list",
  "agent_runtime.projection.inspect",
  "agent_conversation.inspect",
  "agent_conversation.read.v7",
];
const remoteWorker = {
  agentId: "agent-work-3",
  operationId: "spawn-work-3",
  name: "work-3",
  providerId: "claude",
  workspaceId: "workspace-remote",
  projectId: "project-remote",
  launchState: "succeeded",
  createdAtMs: 1,
  updatedAtMs: 2,
};
const remoteBinding = {
  schemaVersion: 1,
  interactionSessionId: "interaction-work-3",
  agentId: remoteWorker.agentId,
  providerId: "claude",
  executionProfile: { kind: "provider_default" },
  providerConversationRef: "conversation-work-3",
  runtime: { runtimeGeneration: "runtime-1", providerEpoch: "provider-1" },
  timelineEpoch: "timeline-1",
  bindingRevision: 1,
  historyComplete: true,
  createdAtMs: 1,
  updatedAtMs: 1,
};

/** An SSH backend that ran one Chat worker, work-3, and answers each request
 * for the Agent or Run it names, as the control plane does: an Agent ID it
 * does not know has no conversation binding. */
function remoteWorkerBackend({ cloud = false, providerId = "codex", result = false, exitReason, rows } = {}) {
  const root = mkdtempSync(join(tmpdir(), "dure-remote-transcript-"));
  temporaryRoots.push(root);
  const worker = cloud ? { ...remoteWorker, providerId } : remoteWorker;
  const claudeCloud = cloud && providerId === "claude";
  const binding = { ...remoteBinding, providerId: worker.providerId,
    ...(claudeCloud ? { providerConversationRef: "session_fixture" } : {}) };
  const capabilities = cloud ? [...REMOTE_CAPABILITIES, "agent_conversation.deliver_input.v1",
    "agent_conversation.inspect_input"] : REMOTE_CAPABILITIES;
  const fixture = installRemoteBackendFixture(root, [], {
    capabilities,
  });
  const pageRows = rows ?? [
    {
      cursor: { epoch: "timeline-1", sequence: 1 },
      item: {
        itemId: "item-1",
        turnId: null,
        clientMessageId: null,
        providerMessageId: null,
        body: {
          type: "message",
          role: "assistant",
          markdown: result ? "<https://github.com/sample/repo/pull/7>" : "Waiting for the test run to finish.",
        },
        createdAtMs: 1,
      },
    },
  ];
  const page = {
    binding,
    rows: pageRows,
    liveText: [],
    pendingRequests: [],
    activeTurn: claudeCloud && !result ? { turnId: "turn-1", clientMessageId: "msg-1" } : null,
    latestFailure: null,
    finalCursor: { epoch: "timeline-1", sequence: pageRows.at(-1)?.cursor.sequence ?? 0 },
    hasMore: false,
  };
  if (exitReason) {
    page.rows[0].item.body = {
      type: "lifecycle", state: "session_exited", detail: JSON.stringify({ reason: exitReason }),
    };
  }
  writeFileSync(
    join(fixture.bin, "ssh"),
    `#!/usr/bin/env node
const { appendFileSync, readFileSync } = require("node:fs");
const request = JSON.parse(readFileSync(0, "utf8"));
appendFileSync(process.env.DURE_SESSION_REQUEST_LOG, JSON.stringify(request) + "\\n");
const run = ${JSON.stringify(worker)};
const binding = ${JSON.stringify(binding)};
const cloud = ${cloud};
const body = request.body;
const answers = {
  "agent_spawn.list": () => ({ schemaVersion: 1, nextCursor: null,
    runs: [run].filter((entry) => [entry.name, entry.agentId, entry.operationId].includes(body.selector)) }),
  "agent_runtime.projection.inspect": () => cloud ? { schemaVersion: 1, state: "stable",
    receipt: { schemaVersion: 1, agentId: run.agentId, selectionRevision: 1, providerId: run.providerId,
      executionProfile: binding.executionProfile, permissionMode: "default",
      authority: { interactionProfile: "structured_protocol", binding } },
    projectionContext: { schemaVersion: 1, identity: { kind: "registered" },
      agent: { agentId: run.agentId, providerId: run.providerId, workspaceId: run.workspaceId },
      workspace: { workspaceId: run.workspaceId, projectId: run.projectId, rootPath: "/repo" },
      project: { projectId: run.projectId, rootPath: "/repo" } } }
    : { schemaVersion: 1, state: "unmanaged", agentId: body.agentId },
  "agent_conversation.inspect": () => ({ schemaVersion: 1,
    binding: body.agentId === run.agentId ? binding : null }),
  "agent_conversation.inspect_input": () => ({ schemaVersion: 1, input: null }),
  "agent_conversation.deliver_input": () => ({ schemaVersion: 1, delivery: "queued",
    input: { kind: "queued", receipt: { intent: body, state: "queued" } } }),
  "agent_conversation.read": () => ({ schemaVersion: 1, ...(cloud ? { place: { kind: "cloud" } } : {}),
    read: { type: "page", page: ${JSON.stringify(page)} } }),
};
process.stdout.write(JSON.stringify({
  schemaVersion: 1, apiVersion: "dure.backend-transport/v1", kind: "dure.backend.response",
  requestId: request.requestId,
  backend: { id: "remote-backend", generation: "remote-generation-1", protocol: { major: 1, minor: 0 },
    capabilities: ${JSON.stringify(capabilities)}, observedAtMs: Date.now() },
  result: answers[request.operation](),
}));
`,
  );
  const environment = {
    ...process.env,
    HOME: root,
    DURE_HOME: root,
    HMUX_DISCOVERY_ROOT: join(root, "discovery"),
    DURE_HMUX_BIN: join(root, "must-not-start-hmux"),
    DURE_SESSION_REQUEST_LOG: fixture.requestLog,
    DURE_BACKEND_SSH_REFERENCE_PROFILE: "remote-build",
    DURE_BACKEND_KNOWN_HOSTS_FILE: fixture.knownHostsFile,
    PATH: `${fixture.bin}:${process.env.PATH}`,
  };
  delete environment.DURE_APP_CHANNEL;
  delete environment.HEBBIAN_APP_CHANNEL;
  delete environment.DURE_BACKEND_PROFILE;
  return {
    root,
    environment,
    requests: () =>
      readFileSync(fixture.requestLog, "utf8")
        .trim()
        .split("\n")
        .map((line) => JSON.parse(line))
        .map(({ operation, body }) => ({ operation, body })),
  };
}

describe("dure transcript on a backend", () => {
  it("explains an ended Chat in text and preserves its reason in --json", async () => {
    const exitReason = "ended_while_backend_was_down";
    const { environment } = remoteWorkerBackend({ exitReason });
    const text = await runCli(["transcript", "work-3"], environment);
    expect(text.code, text.stderr).toBe(0);
    expect(text.stdout).toContain("## Session ended\n\nIt ended while Dure's backend was down.");
    expect(text.stdout).toContain(`It ended while Dure's backend was down.\n\n    ${exitReason}`);
    const json = await runCli(["transcript", "work-3", "--json"], environment);
    expect(json.code, json.stderr).toBe(0);
    expect(JSON.parse(json.stdout).entries).toMatchObject([{ kind: "session_exited", text: exitReason }]);
  });

  it("uses only remote evidence from this turn and never calls a stop request a cancellation", () => {
    const place = { kind: "cloud" };
    const row = (body) => ({ item: { turnId: "current", body } });
    const evidence = { type: "provider_evidence", namespace: "antigravity", kind: "cloud_delivery",
      value: { delivery: "stop_requested", projectName: "Fixture" } };
    const page = {
      binding: { providerId: "antigravity", providerConversationRef: "fixture" },
      activeTurn: { turnId: "current" }, rows: [
        row(evidence), row({ type: "message", role: "user", markdown: "Canceled" }),
      ],
    };
    expect(remoteCloudSession(undefined, page)).toBeUndefined();
    expect(remoteCloudSession(place, page)).toMatchObject({ status: "stop_requested", projectName: "Fixture" });
    page.activeTurn.turnId = "next";
    expect(remoteCloudSession(place, page).status).toBe("unconfirmed");
    page.activeTurn = null;
    page.rows.push(row({ type: "lifecycle", state: "turn_canceled" }));
    expect(remoteCloudSession(place, page).status).toBe("canceled");
    page.rows.pop();
    page.rows.push(row({ type: "lifecycle", state: "turn_completed" }));
    expect(remoteCloudSession(place, page).status).toBe("unconfirmed");
    page.rows.splice(1, 0, row({ type: "message", role: "assistant", markdown: "Verified" }));
    expect(remoteCloudSession(place, page).status).toBe("result");
    page.binding.providerId = "codex";
    expect(remoteCloudSession(place, page)).toBeUndefined();
  });

  it("reports an unconfirmed remote state from the CLI when the backend has no evidence", async () => {
    const backend = remoteWorkerBackend({ cloud: true, providerId: "antigravity" });
    const read = await runCli(["read", "work-3", "--json"], backend.environment);
    expect(read.code, read.stderr + read.stdout).toBe(0);
    expect(JSON.parse(read.stdout).cloud).toMatchObject({ provider: "antigravity", status: "unconfirmed" });
  });
  it("uses only authenticated cloud links, never a local session or a link in user text", () => {
    const page = { binding: { providerId: "claude", providerConversationRef: "cse_fixture" }, rows: [
      { item: { body: { type: "message", role: "assistant", markdown: "<https://github.com/sample/repo/pull/6>" } } },
      { item: { body: { type: "message", role: "user", markdown: "<https://github.com/sample/repo/pull/7>" } } },
      { item: { body: { type: "provider_evidence", namespace: "claude", kind: "cloud_delivery", value: { delivery: "queued" } } } },
    ] };
    expect(claudeCloudSession(undefined, page)).toBeUndefined();
    const cloud = claudeCloudSession({ kind: "cloud" }, page);
    expect(cloud?.delivery).toBe("queued");
    expect(cloud?.result).toBeUndefined();
    page.binding.providerConversationRef = "session_fake/../../redirect";
    expect(claudeCloudSession({ kind: "cloud" }, page)).toBeUndefined();
  });
  it.each([false, true])("shows a Claude session with a GitHub result only when observed (%s)", async (result) => {
    const backend = remoteWorkerBackend({ cloud: true, providerId: "claude", result });
    const read = await runCli(["read", "work-3", "--json"], backend.environment);
    expect(read.code, read.stderr + read.stdout).toBe(0);
    expect(JSON.parse(read.stdout).cloud).toEqual({
      provider: "claude", delivery: "sent", url: "https://claude.ai/code/session_fixture",
      status: result ? "result" : "working", stop: "Open Claude to stop this cloud session.",
      ...(result ? { result: "https://github.com/sample/repo/pull/7" } : {}),
    });
  });
  it("reads an active cloud child whose local client dropped without an Error heading and keeps the JSON diagnostic", async () => {
    const cause = "Codex CLI ended with exit status: 1.";
    const reason =
      `Dure lost contact with this Codex Cloud turn. The agent may still be working in the cloud. ${cause}`;
    const backend = remoteWorkerBackend({
      cloud: true,
      providerId: "codex",
      rows: [
        {
          cursor: { epoch: "timeline-1", sequence: 1 },
          item: {
            itemId: "item-1",
            turnId: "turn-1",
            clientMessageId: "prompt-1",
            providerMessageId: null,
            body: { type: "message", role: "user", markdown: "Fix the bug" },
            createdAtMs: 1,
          },
        },
        {
          cursor: { epoch: "timeline-1", sequence: 2 },
          item: {
            itemId: "item-2",
            turnId: "turn-1",
            clientMessageId: "prompt-1",
            providerMessageId: null,
            body: {
              type: "lifecycle",
              state: "session_exited",
              detail: JSON.stringify({
                kind: "codex_cloud_contact_lost",
                reason,
                cause,
                resumable: true,
                followed: true,
              }),
            },
            createdAtMs: 2,
          },
        },
        {
          cursor: { epoch: "timeline-1", sequence: 3 },
          item: {
            itemId: "item-3",
            turnId: "turn-1",
            clientMessageId: "prompt-1",
            providerMessageId: null,
            body: { type: "lifecycle", state: "session_ready", detail: null },
            createdAtMs: 3,
          },
        },
        {
          cursor: { epoch: "timeline-1", sequence: 4 },
          item: {
            itemId: "item-4",
            turnId: null,
            clientMessageId: "cloud-answer-item-2",
            providerMessageId: null,
            body: { type: "queued_input", state: "queued" },
            createdAtMs: 4,
          },
        },
      ],
    });
    const text = await runCli(["read", "work-3"], backend.environment);
    expect(text.code, text.stderr).toBe(0);
    expect(text.stdout).toContain("## Cloud contact lost (turn may still be running)");
    expect(text.stdout).toContain(`    ${cause}`);
    expect(text.stdout).toContain("Dure will try to get its answer.");
    expect(text.stdout).toContain(`\`dure wait ${remoteWorker.agentId} --backend remote-build\``);
    expect(text.stdout).toContain(`\`dure runs show ${remoteWorker.agentId} --backend remote-build\``);
    expect(text.stdout).not.toContain("## Error");
    expect(text.stdout).not.toContain("Session ended");

    const json = await runCli(["read", "work-3", "--json"], backend.environment);
    expect(json.code, json.stderr).toBe(0);
    expect(JSON.parse(json.stdout).entries).toMatchObject([
      { kind: "message", role: "user", text: "Fix the bug" },
      {
        kind: "cloud_contact_lost",
        code: "cloud_client_lost",
        cause,
        resumable: true,
        followed: true,
        text: reason,
      },
    ]);
  });

  it("reads, follows up and shows the same headless Cloud Run by name", async () => {
    const backend = remoteWorkerBackend({ cloud: true });
    const cli = async (...args) => {
      const result = await runCli([...args, "--json"], backend.environment);
      expect(result.code, result.stderr + result.stdout).toBe(0);
      return JSON.parse(result.stdout);
    };
    expect(await cli("read", "work-3")).toMatchObject({ binding: { agentId: remoteWorker.agentId },
      entries: [{ role: "assistant", text: "Waiting for the test run to finish." }] });
    expect(await cli("runs", "show", "work-3")).toMatchObject({ run: { agentId: remoteWorker.agentId } });
    await cli("send", "--backend", "remote-build", "work-3", "continue");
    const inputs = backend.requests().filter(({ operation }) => operation === "agent_conversation.deliver_input");
    expect(inputs).toMatchObject([{ body: { interactionSessionId: remoteBinding.interactionSessionId,
      input: expect.stringContaining("continue") } }]);
  });

  it.each([
    ["the app lists no Agent", []],
    [
      "the app lists a local terminal Agent with that name",
      [
        {
          id: "agent-local-work-3",
          name: "work-3",
          provider: "claude",
          project: "local-project",
          sessionId: "session-local",
          runtimeBinding: {
            runtime: "hmux_managed_v1",
            source: "local",
            hostId: "local",
            sessionId: "session-local",
            workspaceId: "workspace-local",
          },
        },
      ],
    ],
    [
      "the app lists a Chat Agent with that name on another backend",
      [
        {
          id: "agent-local-chat",
          name: "work-3",
          provider: "claude",
          project: "local-project",
          interactionProfile: {
            kind: "structured_protocol",
            backendProfileId: "local",
            interactionSessionId: "interaction-local",
          },
        },
      ],
    ],
  ])("reads a Run by its name when %s", async (_case, agents) => {
    const backend = remoteWorkerBackend();
    writeRegistry(backend.root, agents);

    const result = await runCli(
      ["transcript", "work-3", "--backend", "remote-build", "--json"],
      backend.environment,
    );

    expect(result.stderr).toBe("");
    expect(result.code).toBe(0);
    expect(JSON.parse(result.stdout)).toMatchObject({
      binding: { agentId: remoteWorker.agentId },
      entries: [{ role: "assistant", text: "Waiting for the test run to finish." }],
    });
    expect(backend.requests().slice(0, 2)).toEqual([
      {
        operation: "agent_spawn.list",
        body: { schemaVersion: 1, selector: "work-3" },
      },
      {
        operation: "agent_conversation.inspect",
        body: { schemaVersion: 1, agentId: remoteWorker.agentId },
      },
    ]);
  });

  it("reads a Run by its name on the default backend, as a lead with no app does", async () => {
    const backend = remoteWorkerBackend();

    const result = await runCli(["transcript", "work-3", "--json"], backend.environment);

    expect(result.stderr).toBe("");
    expect(result.code).toBe(0);
    expect(JSON.parse(result.stdout).binding.agentId).toBe(remoteWorker.agentId);
  });

  it("still reads an exact Agent ID", async () => {
    const backend = remoteWorkerBackend();

    const result = await runCli(
      ["transcript", remoteWorker.agentId, "--backend", "remote-build", "--json"],
      backend.environment,
    );

    expect(result.stderr).toBe("");
    expect(result.code).toBe(0);
    expect(JSON.parse(result.stdout).binding.agentId).toBe(remoteWorker.agentId);
  });

  it("names the backend when no Agent there matches", async () => {
    const backend = remoteWorkerBackend();
    writeRegistry(backend.root, []);

    const result = await runCli(
      ["transcript", "work-9", "--backend", "remote-build"],
      backend.environment,
    );

    expect(result.code).not.toBe(0);
    expect(result.stdout).toBe("");
    expect(result.stderr).toContain("remote-build");
    expect(result.stderr).toContain("work-9");
    expect(result.stderr).not.toContain("no structured conversation transcript");
    expect(backend.requests().map((request) => request.operation)).not.toContain(
      "agent_conversation.inspect",
    );
  });
});
