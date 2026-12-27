import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { spawn } from "node:child_process";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { afterEach, describe, expect, it, vi } from "vitest";
import { collectSpaceQuery, formatSpaceQuery } from "../cli/lib/space-query.mjs";
import {
  hmuxSession as numberedFixtureSession,
  installHmuxStub as installCanonicalHmuxStub,
  runSessionCli as runCli,
} from "./lib/dure-session-test-fixture.mjs";
import { installRemoteBackendFixture as installSshBackendFixture } from "./lib/dure-cli-ssh-fixture.mjs";

const temporaryRoots = [];
const servers = [];

afterEach(async () => {
  await Promise.all(servers.splice(0).map((server) => new Promise((resolve) => server.close(resolve))));
  for (const root of temporaryRoots.splice(0)) {
    rmSync(root, { recursive: true, force: true });
  }
});

/** A connected-app stand-in on loopback; the CLI runs asynchronously so it can answer. */
async function startAppFixture(root, capabilities, respond) {
  const requests = [];
  const server = createServer((incoming, response) => {
    let body = "";
    incoming.setEncoding("utf8");
    incoming.on("data", (chunk) => {
      body += chunk;
    });
    incoming.on("end", () => {
      requests.push({ url: incoming.url, body: JSON.parse(body) });
      const result = respond(requests.at(-1));
      response.writeHead(result.status, { "Content-Type": "application/json" });
      response.end(JSON.stringify(result.body));
    });
  });
  servers.push(server);
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  writeFileSync(
    join(root, "server.json"),
    JSON.stringify({
      schemaVersion: 1,
      apiVersion: 1,
      packageVersion: "0.1.4",
      buildId: "0.1.4+fixture",
      port: server.address().port,
      token: "client-control-token",
      channel: "stable",
      generation: "client-generation-1",
      capabilities,
      processId: 42,
    }),
  );
  return requests;
}

function runCliAsync(root, hmux, args) {
  return new Promise((resolve) => {
    const child = spawn(process.execPath, [fileURLToPath(new URL("../cli/dure.mjs", import.meta.url)), ...args], {
      env: { PATH: process.env.PATH, DURE_APP_CHANNEL: "stable", DURE_HOME: root, DURE_HMUX_BIN: hmux },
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
    child.on("close", (status) => resolve({ status, stdout, stderr }));
  });
}

function temporaryRoot() {
  const root = mkdtempSync(join(tmpdir(), "dure-spaces-"));
  temporaryRoots.push(root);
  return root;
}

function hostGeneration() {
  return {
    sessionId: "session-1",
    workspaceId: "workspace-1",
    runnerPrincipal: "runner",
    runnerInstance: "runner-1",
    channelEpoch: "7",
    hostInstanceId: "host-1",
    terminalEpoch: "terminal-1",
  };
}

function hmuxSession() {
  return {
    schema_version: 1,
    session_id: "session-1",
    session_name: "codex-1",
    workspace_id: "workspace-1",
    session_class: "managed",
    lifecycle: "ready",
    provider_id: "codex",
    runtime_host: null,
    worktree_alias: null,
    branch: "agent/codex-1",
    launch_program: "codex",
    runner_principal: "runner",
    runner_instance: "runner-1",
    channel_epoch: "7",
    host_instance_id: "host-1",
    terminal_epoch: "terminal-1",
    output_seq: "12",
    host_build_version: "0.1.4",
    supported_protocol: {
      minimum: { major: 1, minor: 0 },
      maximum: { major: 1, minor: 0 },
    },
    capabilities: ["provider_conversation_identity_v1"],
    retirement_policy: null,
    host_process: { process_id: 101, start_marker: "host-start-1" },
    provider_process: { process_id: 202, start_marker: "provider-start-1" },
    endpoint: { kind: "unix_socket", address: "/private/runtime.sock" },
    created_unix_ms: "1000",
    lifecycle_changed_unix_ms: "2000",
    exit: null,
    manifestLifecycle: "ready",
    effectiveLifecycle: "ready",
    health: "healthy",
    recoverability: "live_attach",
    workingDirectory: {
      terminal_epoch: "terminal-1",
      observed_through_output_seq: "11",
      path: "/repo/worktree",
      source: "process_inspection",
    },
    providerConversationIdentity: {
      session_id: "session-1",
      workspace_id: "workspace-1",
      runner_principal: "runner",
      runner_instance: "runner-1",
      channel_epoch: "7",
      host_instance_id: "host-1",
      terminal_epoch: "terminal-1",
      revision: "3",
      observed_through_output_seq: "11",
      provider_id: "codex",
      conversation_id: "conversation-1",
      source: "provider_event",
    },
    recoveredPresentation: null,
  };
}

function binding(source, hostId) {
  return {
    schemaVersion: 1,
    runtime: "hmux_managed_v1",
    source,
    hostId,
    workspaceId: "workspace-1",
    sessionId: "session-1",
  };
}

function clientPresentation(spaces) {
  return {
    schemaVersion: 2,
    complete: true,
    spaces: spaces.map((space) => ({
      ...space,
      windowLabel:
        space.windowLabel ??
        (space.kind === "popout" ? `win-popout-${space.id}` : "main"),
    })),
    limits: { maxSpaces: 64, maxPanesPerSpace: 128, maxTotalPanes: 512 },
    truncation: {
      spaces: false,
      panes: false,
      omittedSpaceCount: 0,
      omittedPaneCount: 0,
    },
  };
}

function pane(id, runtimeBinding, { agentId = null, type = "terminal" } = {}) {
  return {
    id,
    type,
    component: type === "agent" ? "agent" : "terminal",
    agentId,
    binding: runtimeBinding,
  };
}

function writeRegistry(
  root,
  presentation,
  source = "local",
  {
    workspaceId = "workspace-1",
    sessionId = "session-1",
    includeAgent = true,
  } = {},
) {
  mkdirSync(root, { recursive: true });
  const agents = includeAgent
    ? [
        {
          id: "agent-1",
          name: "codex-1",
          displayName: "Codex 1",
          project: "Dure",
          sessionId,
          provider: "codex",
          worktree: "/repo/worktree",
          runtimeBinding: {
            runtime: "hmux_managed_v1",
            source,
            hostId: source === "ssh" ? "remote-build" : "local",
            ...hostGeneration({ workspaceId, sessionId }),
            conversationIdentity: {
              ...hostGeneration({ workspaceId, sessionId }),
              providerId: "codex",
              conversationId: "conversation-1",
            },
          },
        },
      ]
    : [];
  writeFileSync(
    join(root, "agents.json"),
    JSON.stringify({
      version: 3,
      updatedAt: Date.now() - 25,
      clientPresentation: presentation,
      agents,
    }),
    { mode: 0o600 },
  );
}

function numberedHmuxSession(index) {
  const session = hmuxSession();
  const sessionId = `session-${index}`;
  const workspaceId = `workspace-${index}`;
  return {
    ...session,
    session_id: sessionId,
    session_name: `agent-${index}`,
    workspace_id: workspaceId,
    branch: "x".repeat(8_192),
    providerConversationIdentity: {
      ...session.providerConversationIdentity,
      session_id: sessionId,
      workspace_id: workspaceId,
    },
  };
}

const OVERSIZED_SESSION_ID = `session-${"s".repeat(500)}`;
const OVERSIZED_WORKSPACE_ID = `workspace-${"w".repeat(500)}`;

/** A client projection that satisfies every presentation bound on its own — one
 * space, exactly MAX_SPACE_QUERY_PANES_PER_SPACE panes, ids within 512 chars —
 * yet whose 128x8 pane/agent fan-out serializes past
 * MAX_SESSION_QUERY_OUTPUT_BYTES once joined to runtime facts. Returns the Hmux
 * session the panes bind to. */
function oversizedRegistry(root) {
  const paneBinding = {
    schemaVersion: 1,
    runtime: "hmux_managed_v1",
    source: "local",
    hostId: "local",
    workspaceId: OVERSIZED_WORKSPACE_ID,
    sessionId: OVERSIZED_SESSION_ID,
  };
  mkdirSync(root, { recursive: true });
  writeFileSync(
    join(root, "agents.json"),
    JSON.stringify({
      version: 3,
      updatedAt: Date.now() - 25,
      clientPresentation: clientPresentation([
        {
          id: "desk-big",
          name: "Big",
          kind: "desktop",
          panes: Array.from({ length: 128 }, (_, index) =>
            pane(`term:${index}-${"p".repeat(500)}`, paneBinding),
          ),
        },
      ]),
      // 8 is the per-session agent cap in clientProjection(); every pane leaves
      // agentId null so the projection carries all eight candidates.
      agents: Array.from({ length: 8 }, (_, index) => {
        const id = `agent-${index}-${"a".repeat(500)}`;
        return {
          id,
          name: id,
          displayName: id,
          project: id,
          sessionId: OVERSIZED_SESSION_ID,
          provider: "codex",
          worktree: "/repo/worktree",
          runtimeBinding: {
            runtime: "hmux_managed_v1",
            source: "local",
            hostId: "local",
            ...hostGeneration(),
            sessionId: OVERSIZED_SESSION_ID,
            workspaceId: OVERSIZED_WORKSPACE_ID,
          },
        };
      }),
    }),
    { mode: 0o600 },
  );
  const session = hmuxSession();
  return {
    ...session,
    session_id: OVERSIZED_SESSION_ID,
    workspace_id: OVERSIZED_WORKSPACE_ID,
    workingDirectory: {
      ...session.workingDirectory,
      path: `/repo/${"d".repeat(4_000)}`,
    },
    providerConversationIdentity: {
      ...session.providerConversationIdentity,
      session_id: OVERSIZED_SESSION_ID,
      workspace_id: OVERSIZED_WORKSPACE_ID,
    },
  };
}

function installHmuxStub(root, payload, markerPath = null, probeStatuses = {}) {
  return installCanonicalHmuxStub(root, payload, {
    capabilities: ["bounded_session_catalog_query_v1", "exact_session_probe_batch_v1"],
    markerPath,
    probeStatuses,
  });
}

// Shared SSH backend fixture pinned to this file's session payload and the
// spaces capability posture.
function installRemoteBackendFixture(root, options = {}) {
  return installSshBackendFixture(root, [hmuxSession()], {
    capabilities: ["sessions.list", "sessions.show"],
    ...options,
  });
}

describe("Space binding probes", () => {
  const target = (index) => ({ sessionId: String(index).padStart(3, "0"), workspaceId: "work" });
  const local = (index) => pane(`term:${index}`, { ...binding("local", "local"), ...target(index) });
  const desk = (panes, id = "desk") => ({ id, name: id, kind: "desktop", panes });
  const others = desk(Array.from({ length: 128 }, (_, i) => local(i + 1)), "others");
  afterEach(() => vi.restoreAllMocks());
  const success = (value) => ({ kind: "success", stdout: JSON.stringify(value) });
  const healthy = (identity) => ({ ...hostGeneration(), ...identity, status: "healthy", liveness: "alive" });
  const batch = (results) => success({ schemaVersion: 1, complete: results.every((row) => row.liveness !== "unknown"), results });

  async function query(panes, {
    action = "show", agents = [], capabilities = ["exact_session_probe_batch_v1"], probe = (targets) => batch(targets.map(healthy)),
    ...options
  } = {}) {
    const calls = [];
    const execute = async (argv, limits) => {
      calls.push({ argv, limits });
      if (argv.includes("capabilities")) return success({ schemaVersion: 2, capabilities });
      if (argv.includes("list")) return success({
        schemaVersion: 1, complete: true, prioritizedItems: 0,
        sessions: others.panes.map(({ binding: b }) => numberedFixtureSession(1, {
          workspace_id: b.workspaceId, session_id: b.sessionId, health: "unprobed", effectiveLifecycle: "unprobed",
        })),
        truncation: { items: true, omittedCount: 1 },
      });
      expect(argv.slice(0, 5)).toEqual(["hmux", "--json", "session", "probe-batch", "--targets-json"]);
      return probe(JSON.parse(argv[5]));
    };
    const report = await collectSpaceQuery({
      action, spaceId: "desk", sessionQuery: { execute, ...options },
      registry: { state: "available", agents, clientPresentation: clientPresentation([others, desk(panes)]) },
    });
    return { report, calls };
  }

  it.each([
    ["show", null, "hmux_session_query_unavailable"],
    ["list", null, "hmux_session_query_unavailable"],
    ["list", "process.exit(1)", "hmux_session_query_failed"],
    ["show", "setTimeout(() => {}, 10000)", "hmux_session_query_timeout"],
    ["show", "console.log('{')", "dure_session_hmux_incompatible"],
  ])("reports a capability failure through spaces %s (%s) as %s", (action, script, code) => {
    const root = temporaryRoot();
    writeRegistry(root, clientPresentation([desk([local(1)])]));
    const hmux = join(root, "hmux.mjs");
    if (script) writeFileSync(hmux, `#!/usr/bin/env node\n${script}\n`, { mode: 0o700 });
    const args = action === "show" ? ["show", "desk"] : ["list"];
    if (code === "hmux_session_query_timeout") args.push("--deadline-ms", "250");
    const result = runCli(root, hmux, ["spaces", ...args, "--json"]);
    expect(result.status).toBe(2);
    expect(JSON.parse(result.stdout)).toMatchObject({
      kind: "dure.spaces.error", action, error: { code, upstream: "sessions.list" },
    });
  });

  it("refuses a confirmed bulk close when Hmux is missing", async () => {
    const root = temporaryRoot();
    writeRegistry(root, clientPresentation([desk([local(1)])]));
    const requests = await startAppFixture(root, ["pane.close_expected_binding_v1"], () => ({ status: 500, body: {} }));
    const result = await runCliAsync(root, join(root, "missing-hmux"), [
      "client", "pane", "close", "--space-id", "desk", "--exited", "--yes", "--json",
    ]);
    expect(result.status).toBe(2);
    expect(JSON.parse(result.stderr)).toMatchObject({
      kind: "dure.client_pane.error", action: "close", error: { code: "hmux_session_query_unavailable" },
    });
    expect(requests).toEqual([]);
  });

  it("keeps a slow batch's answered rows when startup takes longer than the probe grace", () => {
    const root = temporaryRoot();
    writeRegistry(root, clientPresentation([desk([local(1), local(2)])]));
    const hmux = join(root, "slow-hmux.mjs");
    writeFileSync(hmux, `#!/usr/bin/env node
if (process.argv.includes("capabilities")) {
  console.log(JSON.stringify({ schemaVersion: 2, capabilities: ["exact_session_probe_batch_v1"] }));
} else {
  const budget = Number(process.argv[process.argv.indexOf("--probe-budget-ms") + 1]);
  setTimeout(() => console.log(JSON.stringify({
    schemaVersion: 1, complete: false, results: ${JSON.stringify([
      healthy(target(1)), { ...target(2), status: "unprobed", liveness: "unknown" },
    ])},
  })), budget + 150);
}
`, { mode: 0o700 });
    const result = runCli(root, hmux, ["spaces", "show", "desk", "--probe-budget-ms", "100", "--json"]);
    expect(result.status).toBe(0);
    expect(JSON.parse(result.stdout)).toMatchObject({
      partial: true, truncation: { runtimeSessions: { omittedCount: 1 } },
      space: { panes: [{ runtime: { state: "current" } }, { runtime: { state: "unavailable" } }] },
    });
  });

  it("uses the provider from an exact conversation identity before the registered Agent", async () => {
    const bound = binding("local", "local");
    const agent = pane("agent:a", bound, { agentId: "a", type: "agent" });
    const identity = { ...hmuxSession().providerConversationIdentity, provider_id: "claude" };
    const { report } = await query([agent, pane("terminal", bound)], {
      agents: [{ id: "a", provider: "codex", runtimeBinding: { ...bound, ...hostGeneration() } }],
      capabilities: ["exact_session_probe_batch_v1", "exact_session_probe_provider_conversation_identity_v1"],
      probe: () => batch([{ ...healthy(hostGeneration()), providerConversationIdentity: identity }]),
    });
    expect(report.space.panes.map(({ runtime }) => runtime.session.provider.id)).toEqual(["claude", "claude"]);
  });

  it("uses only the pane's own exact Agent when the receipt's provider identity is invalid", async () => {
    const bound = binding("local", "local");
    const agents = [{}, { terminalEpoch: "old" }, { workspaceId: "other" }, { hostId: "other" },
      { sessionId: "other" }, { terminalEpoch: undefined }].map((override, i) => ({
      id: String(i), provider: "codex", runtimeBinding: { ...bound, ...hostGeneration(), ...override },
    }));
    const panes = agents.map(({ id }) => pane(`agent:${id}`, bound, { agentId: id, type: "agent" }));
    for (const invalid of [{ session_id: "other" }, { workspace_id: "other" }, { terminal_epoch: "old" },
      { observed_through_output_seq: "13" }, { provider_id: "" }]) {
      const { report } = await query([...panes, pane("terminal", bound)], {
        agents,
        capabilities: ["exact_session_probe_batch_v1", "exact_session_probe_provider_conversation_identity_v1",
          "exact_session_probe_runtime_state_v1"],
        probe: () => batch([{ ...healthy(hostGeneration()), outputSequence: "12",
          providerConversationIdentity: { ...hmuxSession().providerConversationIdentity, provider_id: "claude", ...invalid },
        }]),
      });
      expect(report.space.panes.map(({ runtime }) => runtime.session.provider.id), JSON.stringify(invalid))
        .toEqual(["codex", null, null, null, null, null, null]);
    }
  });

  it("asks only for target 129, once, despite 128 other bindings and another host with the same ID", async () => {
    vi.spyOn(Date, "now").mockReturnValue(1000);
    const remote = pane("ssh", { ...binding("ssh", "other"), ...target(129) });
    const { report, calls } = await query([local(129), remote, { ...local(129), id: "copy" }], {
      capabilities: ["bounded_session_catalog_query_v1", "exact_session_probe_batch_v1"],
    });
    expect(report.space.runtimeStates).toEqual({ current: 2, unavailable: 1, stale: 0, ambiguous: 0 });
    expect(report.space.panes[1].runtime.reason).toBe("backend_target_mismatch");
    expect(calls.map(({ argv }) => argv)).toEqual([
      ["hmux", "capabilities", "--json"],
      ["hmux", "--json", "session", "probe-batch", "--targets-json", JSON.stringify([target(129)]),
        "--probe-budget-ms", "1000"],
    ]);
  });

  it("separates absence, replacement, ambiguous discovery and an unknown lookup within one batch", async () => {
    const { report } = await query([1, 2, 3, 4, 5].map(local), {
      probe: () => batch([
        { ...target(1), status: "not_found", liveness: "dead" },
        { ...healthy(target(2)), status: "generation_changed", liveness: "unknown" },
        ...["hmux_session_ambiguous", "hmux_discovery_generation_ambiguous", "hmux_discovery_failed"]
          .map((errorCode, i) => ({ ...target(i + 3), status: "lookup_failed", liveness: "unknown", errorCode })),
      ]),
    });
    expect(report.space.panes.map(({ runtime }) => [runtime.state, runtime.reason])).toEqual([
      ["stale", "bound_session_absent"], ["stale", "runtime_generation_changed"],
      ["ambiguous", "bound_session_ambiguous"], ["ambiguous", "bound_session_ambiguous"],
      ["unavailable", "runtime_snapshot_partial"],
    ]);
    expect(report.partial).toBe(true);
  });

  it.each([
    ["timeout", { kind: "timeout" }], ["missing", batch([])], ["unreadable", { kind: "success", stdout: "{" }],
    ["wrong workspace", batch([{ ...target(1), workspaceId: "wrong", status: "not_found", liveness: "dead" }])],
    ["unprobed", batch([{ ...target(1), status: "unprobed", liveness: "unknown" }])],
    ["missing status", batch([target(1)])],
  ])("keeps the %s answer unavailable without retrying through the catalog", async (_, result) => {
    const { report, calls } = await query([local(1)], { probe: () => result });
    expect(report).toMatchObject({
      complete: false, partial: true, truncation: { runtimeSessions: { items: true, omittedCount: 1 } },
      space: { panes: [{ runtime: { state: "unavailable", reason: "runtime_snapshot_partial", session: null } }] },
    });
    expect(calls).toHaveLength(2);
  });

  it.each([
    ["the probe command fails", { kind: "nonzero", code: 1, stdout: "" }, "hmux_session_query_failed"],
    ["the probe command can't start", { kind: "unavailable", stdout: "" }, "hmux_session_query_unavailable"],
    ["Hmux can't read its discovery root", batch([1, 2].map((id) =>
      ({ ...target(id), status: "lookup_failed", liveness: "unknown", errorCode: "hmux_discovery_failed" }))), "hmux_session_query_failed"],
  ])("reports an error when %s", async (_, result, code) => {
    const { report } = await query([1, 2].map(local), { probe: () => result });
    expect(report).toMatchObject({ kind: "dure.spaces.error", error: { code, upstream: "sessions.list" } });
  });

  it.each(["stale_transport", "incompatible_protocol"])("names the provider of the pane's own Agent for a %s session", async (status) => {
    const bound = binding("local", "local");
    const { report } = await query([pane("agent:a", bound, { agentId: "a", type: "agent" })], {
      agents: [{ id: "a", provider: "codex", runtimeBinding: { ...bound, ...hostGeneration() } }],
      probe: () => batch([{ ...healthy(hostGeneration()), status, liveness: "dead" }]),
    });
    expect(report.space.panes[0].runtime).toMatchObject({ state: "unavailable", session: { provider: { id: "codex" } } });
  });

  it("splits a Space whose exact IDs would overflow one command argument", async () => {
    const panes = Array.from({ length: 128 }, (_, i) =>
      pane(String(i), { ...binding("local", "local"), sessionId: String(i).padStart(512, "界") }));
    const { report, calls } = await query(panes);
    expect(report.space.runtimeStates.current).toBe(128);
    expect(calls.length).toBeGreaterThan(2);
    expect(calls.slice(1).flatMap(({ argv }) => JSON.parse(argv[5]).map((t) => t.sessionId)))
      .toEqual(panes.map((p) => p.binding.sessionId).sort());
  });

  it("charges the complete wire bytes before starting another batch", async () => {
    const { report, calls } = await query([local(129)], {
      action: "list", probe: (targets) => {
        const result = batch(targets.map(healthy));
        return { ...result, stdout: result.stdout.padEnd(1024 * 1024) };
      },
    });
    expect(calls).toHaveLength(2);
    expect(report.truncation.runtimeSessions).toEqual({ items: true, omittedCount: 1 });
  });

  it("shares time and capture limits across list batches and counts a repeated binding in both Spaces", async () => {
    const now = vi.spyOn(Date, "now").mockReturnValue(1000);
    const { report, calls } = await query([local(1), local(129)], {
      action: "list", probe: (targets) => {
        now.mockReturnValue(1250);
        return batch(targets.map(healthy));
      },
    });
    expect(report.spaces.map((space) => space.runtimeStates.current)).toEqual([128, 2]);
    expect(calls.slice(1).map(({ argv }) => JSON.parse(argv[5]).length)).toEqual([128, 1]);
    expect(calls[2].argv[7]).toBe("750");
    expect(calls[2].limits.timeoutMs).toBe(2250);
    expect(calls[2].limits.maxCaptureBytes).toBeLessThan(calls[1].limits.maxCaptureBytes);
  });

  it("keeps completed rows when a later batch no longer fits the deadline", async () => {
    const now = vi.spyOn(Date, "now").mockReturnValue(1000);
    const { report, calls } = await query([local(1), local(129)], {
      action: "list", deadlineMs: 500, probe: (targets) => {
        now.mockReturnValue(1490);
        return batch(targets.map(healthy));
      },
    });
    expect(calls).toHaveLength(2);
    expect(report).toMatchObject({
      partial: true, truncation: { runtimeSessions: { items: true, omittedCount: 1 } },
      spaces: [{ runtimeStates: { current: 128 } }, { runtimeStates: { current: 1, unavailable: 1 } }],
    });
  });

  it("counts only uncovered targets when the probe budget runs out", async () => {
    const { report, calls } = await query([local(1), local(129)], { action: "list", probeBudgetMs: 0 });
    expect(report).toMatchObject({
      complete: false, partial: true, truncation: { runtimeSessions: { items: true, omittedCount: 129 } },
      spaces: [{ runtimeStates: { unavailable: 128 } }, { runtimeStates: { unavailable: 2 } }],
    });
    expect(calls.every(({ argv }) => argv.includes("capabilities"))).toBe(true);
    expect(formatSpaceQuery(report)).toContain("0 current (partial)");
  });

  it("does not launch Hmux for an empty Space or a foreign binding", async () => {
    for (const panes of [[], [pane("remote", binding("ssh", "other"))]]) {
      const { report, calls } = await query(panes);
      expect(calls).toEqual([]);
      expect(report.space.paneCount).toBe(panes.length);
    }
  });

  it("never asks an SSH profile for a binding on a different host", async () => {
    const requestBackend = vi.fn();
    const { report, calls } = await query([pane("elsewhere", binding("ssh", "other"))], {
      backend: { profile: { id: "asked", transport: { kind: "ssh" } } }, requestBackend,
    });
    expect(requestBackend).not.toHaveBeenCalled();
    expect(calls).toEqual([]);
    expect(report.space.panes[0].runtime.reason).toBe("backend_target_mismatch");
  });

  it("does not infer absence from an empty profile catalog, even if it reports complete", async () => {
    const requestBackend = vi.fn(async () => ({
      backend: { id: "build" }, result: { schemaVersion: 1, complete: true, sessions: [] },
    }));
    const { report, calls } = await query([pane("remote", binding("ssh", "build"))], {
      backend: { profile: { id: "build", transport: { kind: "ssh" },
        expected: { capabilities: ["sessions.list.bounded_catalog_v1"] } } }, requestBackend,
    });
    expect(calls).toEqual([]);
    expect(requestBackend.mock.calls[0][1]).toMatchObject({
      operation: "sessions.list", body: { prioritized: [{ sessionId: "session-1", workspaceId: "workspace-1" }] },
    });
    expect(report.partial).toBe(true);
    expect(report.space.panes[0].runtime.reason).toBe("runtime_snapshot_partial");
  });

  it("uses only the bounded catalog for an older Hmux without the probe", async () => {
    const { report, calls } = await query([local(129)], { capabilities: ["bounded_session_catalog_query_v1"] });
    expect(calls.map(({ argv }) => argv[3] ?? argv[1])).toEqual(["capabilities", "list"]);
    expect(report.space.panes[0].runtime.reason).toBe("runtime_snapshot_partial");
  });
});

describe("dure spaces list/show", () => {
  it("lists client spaces and shows every pane with exact shared runtime facts", () => {
    const root = temporaryRoot();
    const localBinding = binding("local", "local");
    writeRegistry(
      root,
      clientPresentation([
        {
          id: "desktop-a",
          name: "Main",
          kind: "desktop",
          panes: [
            pane("agent:agent-1", localBinding, {
              agentId: "agent-1",
              type: "agent",
            }),
            {
              id: "browser:docs",
              type: "browser",
              component: "browser",
              agentId: null,
              binding: null,
            },
          ],
        },
        {
          id: "desktop-b",
          name: "Second view",
          kind: "desktop",
          panes: [pane("term:second-view", localBinding)],
        },
      ]),
    );
    const hmuxMarker = join(root, "hmux-executed");
    const hmux = installHmuxStub(root, [hmuxSession()], hmuxMarker);

    const listed = runCli(root, hmux, ["spaces", "list", "--json"]);
    expect(listed.status, `${listed.stdout}\n${listed.stderr}`).toBe(0);
    expect(existsSync(hmuxMarker)).toBe(true);
    expect(existsSync(join(root, "server.json"))).toBe(false);
    expect(JSON.parse(listed.stdout)).toMatchObject({
      apiVersion: "dure.spaces/v1",
      kind: "dure.spaces.list",
      complete: true,
      source: { kind: "local_hmux", appDaemonRequired: false },
      spaces: [
        {
          id: "desktop-a",
          paneCount: 2,
          runtimeStates: { current: 1, unavailable: 1 },
        },
        {
          id: "desktop-b",
          paneCount: 1,
          runtimeStates: { current: 1 },
        },
      ],
    });
    expect(JSON.parse(listed.stdout).spaces[0]).not.toHaveProperty("panes");

    const shown = runCli(root, hmux, [
      "spaces",
      "show",
      "desktop-a",
      "--json",
    ]);
    expect(shown.status, `${shown.stdout}\n${shown.stderr}`).toBe(0);
    expect(JSON.parse(shown.stdout)).toMatchObject({
      kind: "dure.spaces.show",
      space: {
        id: "desktop-a",
        panes: [
          {
            id: "agent:agent-1",
            runtime: {
              state: "current",
              session: {
                sessionId: "session-1",
                workspaceId: "workspace-1",
                generation: { hostInstanceId: "host-1", terminalEpoch: "terminal-1" },
                provider: { id: "codex", pid: null, process: { pid: null, startMarker: null } },
                liveness: { state: "alive", exactGeneration: true },
              },
              agentProjection: {
                state: "current",
                requestedAgentId: "agent-1",
                candidates: [{ id: "agent-1" }],
              },
            },
          },
          {
            id: "browser:docs",
            runtime: {
              state: "unavailable",
              reason: "session_binding_unavailable",
            },
          },
        ],
      },
    });
    expect(shown.stdout).not.toContain("/private/runtime.sock");
  });

  it("shows which panes' sessions exited and how long live ones have been idle, mounted or not (#629)", () => {
    const root = temporaryRoot();
    const sessionBinding = (index) => ({
      ...binding("local", "local"),
      workspaceId: `workspace-${index}`,
      sessionId: `session-${index}`,
    });
    writeRegistry(
      root,
      clientPresentation([
        {
          id: "desk-tidy",
          name: "Tidy",
          kind: "desktop",
          panes: [
            pane("term:live", sessionBinding(1)),
            pane("term:gone", sessionBinding(2)),
            { id: "browser:docs", type: "browser", component: "browser", agentId: null, binding: null },
          ],
        },
      ]),
      "local",
      { includeAgent: false },
    );
    const hmux = installCanonicalHmuxStub(root, [
      numberedFixtureSession(1, {
        agentRuntimeState: {
          terminal_epoch: "terminal-1",
          revision: "3",
          observed_through_output_seq: "11",
          lifecycle: "running",
          activity: "waiting",
          attention: "none",
          attention_id: null,
          source: "provider_event",
          turn_completed_count: "1",
        },
        semanticIdleMs: "125000",
      }),
      numberedFixtureSession(2, {
        lifecycle: "exited",
        health: "exited",
        manifestLifecycle: "exited",
        effectiveLifecycle: "exited",
        exit: { kind: "normal", exit_code: 0 },
      }),
    ], {
      capabilities: [
        "bounded_session_catalog_query_v1",
        "exact_session_probe_batch_v1",
        "exact_session_probe_runtime_state_v1",
        "exact_session_probe_semantic_idle_v1",
      ],
    });

    const json = runCli(root, hmux, ["spaces", "show", "desk-tidy", "--json"]);
    expect(json.status, `${json.stdout}\n${json.stderr}`).toBe(0);
    const [live, gone, browser] = JSON.parse(json.stdout).space.panes;
    expect(live.runtime.session.liveness.state).toBe("alive");
    expect(live.runtime.session.idleSinceMs).toBe(
      live.runtime.session.liveness.observedAtMs - 125_000,
    );
    expect(gone.runtime.session.liveness.state).toBe("exited");
    expect(gone.runtime.session.idleSinceMs).toBeNull();
    expect(browser.runtime.session).toBeNull();

    const table = runCli(root, hmux, ["spaces", "show", "desk-tidy"]);
    expect(table.status, `${table.stdout}\n${table.stderr}`).toBe(0);
    const [header, ...rows] = table.stdout.trim().split("\n");
    const columns = header.split("\t");
    expect(columns).toEqual(["PANE", "TYPE", "TITLE", "STATE", "LIVE", "IDLE", "SESSION"]);
    const cells = Object.fromEntries(
      rows.map((row) => {
        const values = row.split("\t");
        return [values[0], Object.fromEntries(columns.map((column, index) => [column, values[index]]))];
      }),
    );
    expect(cells["term:live"]).toMatchObject({ LIVE: "alive", IDLE: "2m 5s", SESSION: "workspace-1/session-1" });
    expect(cells["term:gone"]).toMatchObject({ LIVE: "exited", IDLE: "-", SESSION: "workspace-2/session-2" });
    expect(cells["browser:docs"]).toMatchObject({ STATE: "unavailable", LIVE: "-", IDLE: "-", SESSION: "-" });
  });

  it("closes exactly the panes dure spaces show reports exited, after listing them first (#634)", async () => {
    const root = temporaryRoot();
    const sessionBinding = (index) => ({
      ...binding("local", "local"),
      workspaceId: `workspace-${index}`,
      sessionId: `session-${index}`,
    });
    writeRegistry(
      root,
      clientPresentation([
        {
          id: "desk-tidy",
          name: "Tidy",
          kind: "desktop",
          panes: [
            pane("term:live", sessionBinding(1)),
            pane("term:gone", sessionBinding(2)),
            pane("term:missing", sessionBinding(3)),
            { id: "browser:docs", type: "browser", component: "browser", agentId: null, binding: null },
          ],
        },
      ]),
      "local",
      { includeAgent: false },
    );
    const exited = {
      lifecycle: "exited",
      health: "exited",
      manifestLifecycle: "exited",
      effectiveLifecycle: "exited",
      exit: { kind: "normal", exit_code: 0 },
    };
    const hmux = installCanonicalHmuxStub(root, [
      numberedFixtureSession(1),
      numberedFixtureSession(2, exited),
    ], { capabilities: ["exact_session_probe_batch_v1", "bounded_session_catalog_query_v1"] });
    const requests = await startAppFixture(
      root,
      ["pane.close_expected_binding_v1"],
      () => ({ status: 200, body: { ok: true, closed: { panelId: "term:gone", mode: "persisted" } } }),
    );

    const preview = await runCliAsync(root, hmux, ["client", "pane", "close", "--space-id", "desk-tidy", "--exited"]);
    expect(preview.status, `${preview.stdout}\n${preview.stderr}`).toBe(0);
    expect(preview.stdout).toContain("1 pane in Space Tidy (desk-tidy) has an exited session. Nothing was closed (dry run).");
    expect(preview.stdout).toContain("term:gone\tterminal\t-\tworkspace-2/session-2");
    expect(preview.stdout).not.toContain("term:live");
    // A session missing from the catalog is stale, not proof that it exited.
    expect(preview.stdout).not.toContain("term:missing");
    expect(requests).toEqual([]);

    const closed = await runCliAsync(root, hmux, [
      "client", "pane", "close", "--space-id", "desk-tidy", "--exited", "--yes", "--json",
    ]);
    expect(closed.status, `${closed.stdout}\n${closed.stderr}`).toBe(0);
    expect(JSON.parse(closed.stdout)).toMatchObject({
      kind: "dure.client_pane.close_selection",
      dryRun: false,
      selected: [{ panelId: "term:gone", binding: sessionBinding(2) }],
      closed: [{ panelId: "term:gone", mode: "persisted" }],
      failed: [],
    });
    expect(requests).toEqual([
      {
        url: "/pane/close",
        body: {
          targetPanelId: "term:gone",
          spaceId: "desk-tidy",
          desktopId: "desk-tidy",
          expectedBinding: sessionBinding(2),
          confirm: true,
        },
      },
    ]);
  });

  it("keeps a bound pane current when unrelated session history is truncated", () => {
    const root = temporaryRoot();
    const workspaceId = "workspace-130";
    const sessionId = "session-130";
    const currentBinding = {
      ...binding("local", "local"),
      workspaceId,
      sessionId,
    };
    writeRegistry(
      root,
      clientPresentation([
        {
          id: "desktop-current",
          name: "Current",
          kind: "desktop",
          panes: [pane("term:current", currentBinding)],
        },
      ]),
      "local",
      { workspaceId, sessionId, includeAgent: false },
    );
    const sessions = Array.from({ length: 130 }, (_, index) =>
      numberedHmuxSession(index + 1),
    );
    sessions[129] = {
      ...sessions[129],
      effectiveLifecycle: "unprobed",
      health: "unprobed",
    };
    const hmux = installHmuxStub(root, sessions, null, {
      "session-130": "healthy",
    });

    const shown = runCli(root, hmux, [
      "spaces",
      "show",
      "desktop-current",
      "--json",
    ]);
    expect(shown.status, `${shown.stdout}\n${shown.stderr}`).toBe(0);
    const report = JSON.parse(shown.stdout);
    expect(report).toMatchObject({
      complete: true,
      partial: false,
      truncation: { runtimeSessions: { items: false, omittedCount: 0 } },
      space: {
        runtimeStates: { current: 1, unavailable: 0 },
        panes: [
          {
            id: "term:current",
            runtime: {
              state: "current",
              session: { workspaceId, sessionId },
            },
          },
        ],
      },
    });
    expect(report.limits.maxItems).toBe(128);
  });

  it("does not attribute a replacement generation to the Agent that bound the pane", () => {
    const root = temporaryRoot();
    writeRegistry(root, clientPresentation([{
      id: "main", name: "Main", kind: "desktop",
      panes: [pane("agent:agent-1", binding("local", "local"), { agentId: "agent-1", type: "agent" })],
    }]));
    const hmux = installHmuxStub(root, [{ ...hmuxSession(), terminal_epoch: "replacement", health: "exited" }]);
    const result = runCli(root, hmux, ["spaces", "show", "main", "--json"]);
    expect(JSON.parse(result.stdout).space.panes[0].runtime).toMatchObject({
      state: "stale", reason: "runtime_generation_changed", session: { liveness: { state: "unknown" } },
    });
  });

  it("keeps remote runtime truth shared while clients keep different spaces", () => {
    const queryClient = (clientId, spaceId, paneId) => {
      const root = temporaryRoot();
      const remoteBinding = binding("ssh", "remote-build");
      writeRegistry(
        root,
        clientPresentation([
          {
            id: spaceId,
            name: spaceId,
            kind: "desktop",
            panes: [
              pane(paneId, remoteBinding, {
                agentId: "agent-1",
                type: "agent",
              }),
            ],
          },
        ]),
        "ssh",
      );
      const marker = join(root, "local-hmux-executed");
      const hmux = installHmuxStub(root, [], marker);
      const remote = installRemoteBackendFixture(root);
      const result = runCli(
        root,
        hmux,
        ["spaces", "show", spaceId, "--backend", "remote-build", "--json"],
        {
          PATH: `${remote.bin}:${process.env.PATH}`,
          DURE_BACKEND_KNOWN_HOSTS_FILE: remote.knownHostsFile,
          DURE_BACKEND_SSH_REFERENCE_PROFILE: "remote-build",
          DURE_CLIENT_ID: clientId,
        },
      );
      expect(result.status, `${result.stdout}\n${result.stderr}`).toBe(0);
      expect(existsSync(marker)).toBe(false);
      return JSON.parse(result.stdout);
    };

    const first = queryClient("client-a", "desktop-a", "agent:view-a");
    const second = queryClient("client-b", "desktop-b", "agent:view-b");
    expect(first.source.backend).toMatchObject({
      id: second.source.backend.id,
      generation: second.source.backend.generation,
      protocol: second.source.backend.protocol,
      capabilities: second.source.backend.capabilities,
    });
    expect(first.space.panes[0].runtime.session).toMatchObject({
      sessionId: second.space.panes[0].runtime.session.sessionId,
      workspaceId: second.space.panes[0].runtime.session.workspaceId,
      generation: second.space.panes[0].runtime.session.generation,
      provider: second.space.panes[0].runtime.session.provider,
      cwd: second.space.panes[0].runtime.session.cwd,
      liveness: {
        state: second.space.panes[0].runtime.session.liveness.state,
        health: second.space.panes[0].runtime.session.liveness.health,
        exactGeneration:
          second.space.panes[0].runtime.session.liveness.exactGeneration,
      },
    });
    expect(first).toMatchObject({
      client: { id: "client:client-a" },
      space: { id: "desktop-a", panes: [{ id: "agent:view-a" }] },
    });
    expect(second).toMatchObject({
      client: { id: "client:client-b" },
      space: { id: "desktop-b", panes: [{ id: "agent:view-b" }] },
    });
  });

  it("does not join a pane to a different remote backend target", () => {
    const root = temporaryRoot();
    writeRegistry(
      root,
      clientPresentation([
        {
          id: "desktop-remote",
          name: "Remote",
          kind: "desktop",
          panes: [
            pane("agent:agent-1", binding("ssh", "different-remote"), {
              agentId: "agent-1",
              type: "agent",
            }),
          ],
        },
      ]),
      "ssh",
    );
    const marker = join(root, "local-hmux-executed");
    const hmux = installHmuxStub(root, [], marker);
    const remote = installRemoteBackendFixture(root);

    const result = runCli(
      root,
      hmux,
      ["spaces", "show", "desktop-remote", "--backend", "remote-build", "--json"],
      {
        PATH: `${remote.bin}:${process.env.PATH}`,
        DURE_BACKEND_KNOWN_HOSTS_FILE: remote.knownHostsFile,
        DURE_BACKEND_SSH_REFERENCE_PROFILE: "remote-build",
      },
    );

    expect(result.status, `${result.stdout}\n${result.stderr}`).toBe(0);
    expect(existsSync(marker)).toBe(false);
    expect(JSON.parse(result.stdout)).toMatchObject({
      space: {
        panes: [
          {
            runtime: {
              state: "unavailable",
              reason: "backend_target_mismatch",
              binding: { hostId: "different-remote" },
            },
          },
        ],
      },
    });
  });

  it("returns a typed remote failure without running local Hmux", () => {
    const root = temporaryRoot();
    const remoteBinding = binding("ssh", "remote-build");
    writeRegistry(
      root,
      clientPresentation([
        {
          id: "desktop-remote",
          name: "Remote",
          kind: "desktop",
          panes: [pane("agent:agent-1", remoteBinding)],
        },
      ]),
      "ssh",
    );
    const marker = join(root, "local-hmux-executed");
    const hmux = installHmuxStub(root, [], marker);
    const remote = installRemoteBackendFixture(root, { fail: true });

    const result = runCli(
      root,
      hmux,
      ["spaces", "list", "--backend", "remote-build", "--json"],
      {
        PATH: `${remote.bin}:${process.env.PATH}`,
        DURE_BACKEND_KNOWN_HOSTS_FILE: remote.knownHostsFile,
        DURE_BACKEND_SSH_REFERENCE_PROFILE: "remote-build",
      },
    );
    expect(result.status).toBe(2);
    expect(existsSync(marker)).toBe(false);
    expect(JSON.parse(result.stdout)).toMatchObject({
      kind: "dure.spaces.error",
      source: { kind: "backend_profile", appDaemonRequired: false },
      error: {
        code: "backend_transport_ssh_failed",
        upstream: "sessions.list",
        profileId: "remote-build",
      },
    });
  });

  it("fails closed on absent, invalid, and oversized client projections", () => {
    const root = temporaryRoot();
    const marker = join(root, "local-hmux-executed");
    const hmux = installHmuxStub(root, [hmuxSession()], marker);
    writeFileSync(
      join(root, "agents.json"),
      JSON.stringify({ version: 3, updatedAt: Date.now(), agents: [] }),
      { mode: 0o600 },
    );
    const absent = runCli(root, hmux, ["spaces", "list", "--json"]);
    expect(absent.status).toBe(2);
    expect(JSON.parse(absent.stdout)).toMatchObject({
      error: { code: "dure_space_client_projection_absent" },
    });
    expect(existsSync(marker)).toBe(false);

    writeRegistry(root, {
      ...clientPresentation([]),
      spaces: Array.from({ length: 65 }, (_, index) => ({
        id: `space-${index}`,
        name: `Space ${index}`,
        kind: "desktop",
        panes: [],
      })),
    });
    const oversized = runCli(root, hmux, ["spaces", "list", "--json"]);
    expect(oversized.status).toBe(2);
    expect(JSON.parse(oversized.stdout)).toMatchObject({
      error: { code: "dure_space_client_projection_invalid" },
    });
    expect(existsSync(marker)).toBe(false);
  });

  it("fails closed when the projected report exceeds the output byte bound", () => {
    const root = temporaryRoot();
    const marker = join(root, "local-hmux-executed");
    const hmux = installHmuxStub(root, [oversizedRegistry(root)], marker);

    const shown = runCli(root, hmux, ["spaces", "show", "desk-big", "--json"]);

    expect(shown.status, `${shown.stdout}\n${shown.stderr}`).toBe(2);
    expect(existsSync(marker)).toBe(true);
    expect(JSON.parse(shown.stdout)).toMatchObject({
      apiVersion: "dure.spaces/v1",
      kind: "dure.spaces.error",
      action: "show",
      complete: false,
      error: { code: "dure_space_query_output_limit" },
      limits: { maxOutputBytes: 1024 * 1024 },
    });
    // The bound must fail closed with a small envelope, never by emitting the
    // oversized report it just rejected.
    expect(shown.stdout.length).toBeLessThan(4_096);
  });

  it("rejects an out-of-range deadline without running Hmux", () => {
    const root = temporaryRoot();
    writeRegistry(
      root,
      clientPresentation([
        {
          id: "desk-1",
          name: "Desk",
          kind: "desktop",
          panes: [
            pane("agent:agent-1", binding("local", "local"), {
              agentId: "agent-1",
              type: "agent",
            }),
          ],
        },
      ]),
    );
    const marker = join(root, "local-hmux-executed");
    const hmux = installHmuxStub(root, [hmuxSession()], marker);

    // MAX_SESSION_QUERY_DEADLINE_MS is 10_000 and the minimum is 1; both edges
    // must be refused before any child process is spawned.
    for (const deadlineMs of ["15000", "0"]) {
      for (const command of [
        ["spaces", "list", "--json"],
        ["spaces", "show", "desk-1", "--json"],
      ]) {
        const label = `${command.join(" ")} --deadline-ms ${deadlineMs}`;
        const result = runCli(root, hmux, [
          ...command,
          "--deadline-ms",
          deadlineMs,
        ]);
        expect(result.status, `${label}: ${result.stdout}${result.stderr}`).toBe(
          2,
        );
        expect(JSON.parse(result.stdout), label).toMatchObject({
          kind: "dure.spaces.error",
          complete: false,
          error: {
            code: "dure_session_query_invalid",
            upstream: "sessions.list",
          },
        });
        expect(existsSync(marker), label).toBe(false);
      }
    }

    // The same bound guards the sessions surface that spaces delegates to.
    const sessions = runCli(root, hmux, [
      "sessions",
      "list",
      "--json",
      "--deadline-ms",
      "15000",
    ]);
    expect(sessions.status, `${sessions.stdout}\n${sessions.stderr}`).toBe(2);
    expect(JSON.parse(sessions.stdout)).toMatchObject({
      kind: "dure.sessions.error",
      error: { code: "dure_session_query_invalid" },
    });
    expect(existsSync(marker)).toBe(false);
  });
});


describe("saved Space names and pane titles (#230)", () => {
  it("resolves an unambiguous name and preserves saved pane order and titles without an app", () => {
    const root = temporaryRoot();
    const hmux = installCanonicalHmuxStub(root, []);
    const presentation = clientPresentation([{ id: "desk-a", name: "Review Space", kind: "desktop", panes: [
      { ...pane("term:z", null), title: "Review terminal" },
      { ...pane("term:a", null), title: "Build logs" },
    ] }]);
    presentation.schemaVersion = 3;
    writeRegistry(root, presentation, "local", { includeAgent: false });
    expect(existsSync(join(root, "server.json"))).toBe(false);
    const result = runCli(root, hmux, ["spaces", "show", "Review Space", "--json"]);
    expect(result.status).toBe(0);
    const report = JSON.parse(result.stdout);
    expect(report.space.id).toBe("desk-a");
    expect(report.space.panes.map(({ id, title }) => ({ id, title }))).toEqual([
      { id: "term:z", title: "Review terminal" }, { id: "term:a", title: "Build logs" },
    ]);
    const human = runCli(root, hmux, ["spaces", "show", "desk-a"]);
    expect(human.status).toBe(0);
    expect(human.stdout).toContain("Review terminal");
    expect(human.stdout).toContain("Build logs");
    expect(human.stdout.indexOf("term:z")).toBeLessThan(human.stdout.indexOf("term:a"));
  });

  it("rejects ambiguous or incomplete names while exact IDs remain usable", () => {
    const root = temporaryRoot();
    const hmux = installCanonicalHmuxStub(root, []);
    const presentation = clientPresentation([
      { id: "desk-a", name: "Shared", kind: "desktop", panes: [] },
      { id: "desk-b", name: "Shared", kind: "desktop", panes: [] },
      { id: "Shared", name: "Exact ID wins", kind: "desktop", panes: [] },
    ]);
    writeRegistry(root, presentation, "local", { includeAgent: false });
    const exact = runCli(root, hmux, ["spaces", "show", "Shared", "--json"]);
    expect(exact.status).toBe(0);
    expect(JSON.parse(exact.stdout).space.name).toBe("Exact ID wins");
    presentation.spaces.pop();
    writeRegistry(root, presentation, "local", { includeAgent: false });
    const ambiguous = runCli(root, hmux, ["spaces", "show", "Shared", "--json"]);
    expect(ambiguous.status).toBe(2);
    expect(JSON.parse(ambiguous.stdout).error.code).toBe("dure_space_ambiguous");
    presentation.spaces.pop();
    presentation.complete = false;
    presentation.truncation.spaces = true;
    presentation.truncation.omittedSpaceCount = 1;
    writeRegistry(root, presentation, "local", { includeAgent: false });
    const incomplete = runCli(root, hmux, ["spaces", "show", "Shared", "--json"]);
    expect(incomplete.status).toBe(2);
    expect(JSON.parse(incomplete.stdout).error.code).toBe("dure_space_projection_partial");
    expect(runCli(root, hmux, ["spaces", "show", "desk-a", "--json"]).status).toBe(0);
  });

  it("reads older title-free snapshots with an explicitly unavailable title", () => {
    const root = temporaryRoot();
    const hmux = installCanonicalHmuxStub(root, []);
    writeRegistry(root, clientPresentation([
      { id: "desk-a", name: "Old snapshot", kind: "desktop", panes: [pane("term:a", null)] },
    ]), "local", { includeAgent: false });
    const result = runCli(root, hmux, ["spaces", "show", "Old snapshot", "--json"]);
    expect(result.status).toBe(0);
    expect(JSON.parse(result.stdout).space.panes[0].title).toBeNull();
  });

  it.each([undefined, 42, "unsafe\nlabel", "x".repeat(257)])("rejects malformed title data before querying a runtime (%j)", (title) => {
    const root = temporaryRoot();
    const marker = join(root, "unexpected-runtime-query");
    const hmux = installCanonicalHmuxStub(root, [], { markerPath: marker });
    const presentation = clientPresentation([
      { id: "desk-a", name: "Review", kind: "desktop", panes: [{ ...pane("term:a", null), title }] },
    ]);
    presentation.schemaVersion = 3;
    writeRegistry(root, presentation, "local", { includeAgent: false });
    const result = runCli(root, hmux, ["spaces", "show", "desk-a", "--json"]);
    expect(result.status).toBe(2);
    expect(JSON.parse(result.stdout).error.code).toBe("dure_space_client_projection_invalid");
    expect(existsSync(marker)).toBe(false);
  });
});
