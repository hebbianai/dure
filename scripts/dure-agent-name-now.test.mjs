// Current backend-kept Agent names in `dure ls`, `dure tui`, namesake notes
// and every CLI command that selects an Agent by name (#2690).
import { describe, expect, it, vi } from "vitest";
import { collectAgentManagerChoice } from "../cli/lib/agent-manager-choice.mjs";
import { collectAgentRemoval } from "../cli/lib/agent-remove-command.mjs";
import { collectAgentStop } from "../cli/lib/agent-stop-command.mjs";
import { resolveListedTranscriptAgent } from "../cli/lib/agent-transcript-command.mjs";
import { BackendTransportError } from "../cli/lib/backend-transport.mjs";
import { callerAgent } from "../cli/lib/caller-agent.mjs";
import { runChannelCommand } from "../cli/lib/channel-command.mjs";
import {
  keepsAgentNames,
  listedNow,
  readAgentNames,
  unconfirmedNameBackend,
} from "../cli/lib/listed-agent-names.mjs";
import { liveAgentNames } from "../cli/lib/live-agent-names.mjs";
import { chooseLiveAgent } from "../cli/lib/live-agent-choice.mjs";
import { collectManagedRehostPreview } from "../cli/lib/managed-rehost-preview.mjs";
import { resolveRunAgent } from "../cli/lib/run-agent-selection.mjs";
import { withLaunchNamesakes } from "../cli/lib/run-namesakes.mjs";
import { resolveRunParentAcrossBackends } from "../cli/lib/run-parent.mjs";
import { withAgentNames } from "../cli/lib/session-query-collector.mjs";
import { hostBuildNotices } from "../cli/lib/session-host-build.mjs";
import { sessionTableRow } from "../cli/lib/session-table.mjs";
import { collectManagedAgents } from "../cli/lib/session-tui.mjs";
import { applySessionReport, initialTuiState } from "../cli/lib/session-tui-model.mjs";
import { collectWait, parseWaitArguments } from "../cli/lib/wait-command.mjs";
import { runWhoamiCommand } from "../cli/lib/whoami-command.mjs";
import { hmuxSession, savedClientPresentation, savedPane } from "./lib/dure-session-test-fixture.mjs";
import { runOf, runtimeOf, sendBackend } from "./fixtures/send-backend.mjs";

const NAME_CAPS = [
  "agent_manager.v1",
  "agent_manager.servers.v1",
  "agent_name.v1",
  "agent_spawn.list",
  "agent_runtime.projection.inspect",
  "agent_runtime.stop",
  "sessions.list",
  "team.v1",
  "agent_spawn.parent_claim.v1",
  "agent_spawn.children.v1",
];

function profile(id = "local", { capabilities = NAME_CAPS, transport } = {}) {
  return {
    profile: {
      id,
      transport: transport ?? (id === "local" ? { kind: "local" } : { kind: "ssh" }),
      expected: { capabilities },
    },
    transportOptions: {},
  };
}

function listedAgent(id, {
  name = id,
  displayName,
  backend = "local",
  project = "app",
  sessionId = `session-${id}`,
  workspaceId = "workspace-1",
  chat = false,
} = {}) {
  return {
    id,
    name,
    ...(displayName === undefined ? {} : { displayName }),
    project,
    provider: "codex",
    sessionId,
    ...(chat
      ? {
          interactionProfile: {
            schemaVersion: 1,
            kind: "structured_protocol",
            backendProfileId: backend,
            interactionSessionId: `conv-${id}`,
          },
        }
      : {
          runtimeBinding: backend === "local"
            ? { runtime: "hmux_managed_v1", source: "local", hostId: "local", sessionId, workspaceId }
            : { runtime: "hmux_managed_v1", source: "ssh", hostId: "host-remote", backendProfileId: backend, sessionId, workspaceId },
        }),
  };
}

function namesAnswer(map, { unread = [] } = {}) {
  return ({ body }) => {
    const unreadSet = new Set(unread.filter((id) => body.agentIds.includes(id)));
    const names = {};
    for (const id of body.agentIds) {
      if (unreadSet.has(id)) continue;
      if (Object.hasOwn(map, id)) names[id] = map[id];
    }
    return { schemaVersion: 1, links: [], unread: [...unreadSet], names };
  };
}

function sessionRow(agent, { sessionId = agent.sessionId ?? "session-1", workspaceId = "workspace-1", chat = false, resting = false } = {}) {
  return {
    sessionId,
    workspaceId,
    provider: { id: "codex", pid: 42 },
    liveness: { state: resting ? "exited" : "alive", observedAtMs: 1000 },
    clientProjection: chat || resting
      ? { state: "absent", agents: [] }
      : { state: "current", agents: [{ id: agent.id, name: agent.name, ...(agent.displayName ? { displayName: agent.displayName } : {}) }] },
    ...(chat ? { chatRuntime: { agentId: agent.id, name: agent.name, accountReference: "default" } } : {}),
    ...(resting ? { resting: { agentId: agent.id, name: agent.name, sinceMs: 500 } } : {}),
  };
}

describe("readAgentNames and unread handling", () => {
  it("reads names in batches of 128 and honours the unread list", async () => {
    const ids = Array.from({ length: 130 }, (_, i) => `agent-${String(i).padStart(4, "0")}`);
    const batches = [];
    const requestBackend = vi.fn(async (_p, req) => {
      batches.push(req.body.agentIds.length);
      const unread = req.body.agentIds.includes("agent-0005") ? ["agent-0005"] : [];
      const names = {};
      if (req.body.agentIds.includes("agent-0000")) names["agent-0000"] = "First";
      if (req.body.agentIds.includes("agent-0129")) names["agent-0129"] = "Last";
      if (req.body.agentIds.includes("agent-0001")) names["agent-0001"] = null;
      return { result: { schemaVersion: 1, links: [], unread, names } };
    });
    const res = await readAgentNames(profile("local"), ids, { requestBackend });
    expect(batches).toEqual([128, 2]);
    expect(res.names.get("agent-0000")).toBe("First");
    expect(res.names.get("agent-0129")).toBe("Last");
    expect(res.names.has("agent-0001")).toBe(false);
    expect(res.names.has("agent-0005")).toBe(false);
    expect(res.unread.has("agent-0005")).toBe(true);
  });

  it("skips older backends and rejects malformed unread/names payloads", async () => {
    const requestBackend = vi.fn();
    expect(keepsAgentNames(profile("local", { capabilities: ["agent_manager.v1"] }))).toBe(false);
    expect(await readAgentNames(profile("local", { capabilities: ["agent_manager.v1"] }), ["agent-1"], { requestBackend })).toBeNull();
    expect(requestBackend).not.toHaveBeenCalled();

    for (const bad of [
      { schemaVersion: 1, links: [], names: {} }, // missing unread array
      { schemaVersion: 1, links: [], unread: ["agent-1"], names: { "agent-1": "Conflict" } }, // in both unread and names
      { schemaVersion: 1, links: [], unread: ["agent-1", "agent-1"], names: {} }, // duplicate unread
      { schemaVersion: 1, links: [], unread: [], names: { "agent-1": 42 } }, // invalid name type
    ]) {
      expect(await readAgentNames(profile("local"), ["agent-1"], { requestBackend: async () => ({ result: bad }) })).toBeNull();
    }
  });
});

describe("dure ls, dure tui and run --name namesake note", () => {
  it("shows the backend's kept name in dure ls (including an unnamed agent whose list name was its ID), updates duplicate detection, and works in dure tui", async () => {
    const a = listedAgent("agent-aaaa1111", { name: "agent-aaaa1111" });
    const b = listedAgent("agent-bbbb2222", { name: "codex-2", displayName: "Old B", sessionId: "session-b" });
    const c = listedAgent("agent-cccc3333", { name: "codex-3", sessionId: "session-c", chat: true });
    const backend = profile("local");
    const requestBackend = vi.fn(async (_p, req) => {
      if (req.operation === "agent_manager.links") {
        return {
          result: namesAnswer({
            "agent-aaaa1111": "Phone messages",
            "agent-bbbb2222": "Phone messages",
            "agent-cccc3333": "Chat helper",
          })(req),
        };
      }
      throw new Error(`Unexpected ${req.operation}`);
    });
    const baseReport = {
      kind: "dure.sessions.list",
      source: { kind: "backend", profileId: "local" },
      inventoryComplete: true,
      observationComplete: true,
      aliveComplete: true,
      truncation: { items: false },
      sessions: [sessionRow(a), sessionRow(b), sessionRow(c, { chat: true })],
    };
    const report = await withAgentNames(async () => baseReport)({ backend, requestBackend });
    expect(report.sessions[0].clientProjection.agents[0].givenName).toBe("Phone messages");
    expect(sessionTableRow(report.sessions[0]).split("\t")[11]).toBe("Phone messages");
    expect(sessionTableRow(report.sessions[2]).split("\t")[11]).toBe("Chat helper");
    // Duplicate agent notice sees both agents now named "Phone messages".
    const dupes = liveAgentNames(report).filter((g) => g.count > 1);
    expect(dupes).toHaveLength(1);
    expect(dupes[0]).toMatchObject({ name: "Phone messages", count: 2 });

    // TUI model displays the backend's givenName (rows are sorted by name).
    const tuiState = applySessionReport(initialTuiState(), report);
    expect(tuiState.rows.map((r) => r.agent)).toEqual(["Chat helper", "Phone messages", "Phone messages"]);

    // Host-build rehost notice uses the backend's givenName, not stale agents.json displayName.
    const olderSession = {
      ...report.sessions[1],
      clientProjection: {
        state: "current",
        agents: [{ id: b.id, name: b.name, displayName: b.displayName, project: "app", givenName: "Phone messages" }],
      },
      hostBuild: { id: "0.1.0", version: "0.1.0", installedId: "0.2.0", installedVersion: "0.2.0", state: "older" },
    };
    expect(hostBuildNotices([olderSession]).join("\n")).toContain("dure hmux rehost --name 'app/Phone messages'");
  });

  it("collectManagedAgents (dure tui) attaches backend kept names", async () => {
    const a = listedAgent("agent-tui1", { name: "codex-1", displayName: "Old TUI", sessionId: "session-1" });
    const backend = profile("local");
    const requestBackend = vi.fn(async (_p, req) => {
      if (req.operation === "sessions.list") {
        return {
          result: {
            schemaVersion: 1,
            complete: true,
            sessions: [hmuxSession(1)],
          },
        };
      }
      if (req.operation === "agent_manager.links") {
        return { result: namesAnswer({ "agent-tui1": "Renamed TUI" })(req) };
      }
      if (req.operation === "agent_runtime.projection.inspect") {
        return { result: runtimeOf("agent-tui1", { state: "stable" }) };
      }
      return { result: { schemaVersion: 1, agents: [] } };
    });
    const collect = collectManagedAgents({
      backend,
      localBackend: backend,
      loadRegistry: () => ({ state: "available", agents: [a] }),
      requestBackend,
    });
    const report = await collect();
    expect(report.sessions[0].clientProjection.agents[0].givenName).toBe("Renamed TUI");
  });

  it("withLaunchNamesakes (dure run --name) reads backend kept names instead of stale list names", async () => {
    const backend = profile("local");
    const chatSession = hmuxSession(1, {
      chatRuntime: {
        agentId: "agent-live1",
        name: "Old Name",
        interactionSessionId: "chat-1",
        timelineEpoch: "timeline",
        lifecycle: "running",
        activity: "waiting",
        attention: "none",
        turnCompletedSequence: "1",
        executionProfile: { kind: "provider_default" },
      },
    });
    const runWith = async (explicitName) => {
      let namesRead;
      const ready = new Promise((resolve) => { namesRead = resolve; });
      const requestBackend = vi.fn(async (_p, req) => {
        if (req.operation === "sessions.list") {
          return { result: { schemaVersion: 1, complete: true, sessions: [chatSession] } };
        }
        if (req.operation === "agent_manager.links") {
          setTimeout(namesRead, 0);
          return { result: namesAnswer({ "agent-live1": "Reviewer" })(req) };
        }
        throw new Error(`Unexpected ${req.operation}`);
      });
      return withLaunchNamesakes({
        explicitName,
        registry: { state: "available", agents: [] },
        backend,
        requestBackend,
      }, async () => {
        await ready;
        await new Promise((r) => setTimeout(r, 10));
        return { report: { receipt: { plan: { agentId: "agent-new" } } } };
      });
    };

    const withNew = await runWith("Reviewer");
    expect(withNew.report.namesakes).toMatchObject({ name: "Reviewer", count: 1 });

    const withOld = await runWith("Old Name");
    expect(withOld.report.namesakes).toBeUndefined();
  });
});

describe("multi-backend selection (review point 1) and unread protection (review point 4)", () => {
  it("asks both local and server backends so a local rename to a server agent's stale name never stops the server agent", async () => {
    const localA = listedAgent("agent-local-a", { name: "codex-1", displayName: "old-a", backend: "local" });
    const serverB = listedAgent("agent-server-b", { name: "codex-2", displayName: "reviewer", backend: "devbox" });
    const registry = { state: "available", agents: [localA, serverB] };
    const local = profile("local");
    const devbox = profile("devbox");
    const stopCalls = [];
    const requestBackend = vi.fn(async (p, req) => {
      if (req.operation === "agent_manager.links") {
        if (p.id === "local") return { result: namesAnswer({ "agent-local-a": "reviewer" })(req) };
        if (p.id === "devbox") return { result: namesAnswer({ "agent-server-b": "reviewer" })(req) };
      }
      if (req.operation === "agent_runtime.stop") {
        stopCalls.push({ backend: p.id, agentId: req.body.agentId });
        return { result: { schemaVersion: 1, stopped: true } };
      }
      if (req.operation === "agent_runtime.projection.inspect") {
        return { result: runtimeOf(req.body.agentId, { state: "stable" }) };
      }
      if (req.operation === "agent_spawn.list") {
        return { result: { schemaVersion: 1, nextCursor: null, runs: [] } };
      }
      throw new Error(`Unexpected ${p.id}:${req.operation}`);
    });
    const resolveBackend = async (id) => (id === "devbox" ? devbox : local);

    // Both A (local) and B (devbox) are named "reviewer" -> MUST refuse as ambiguous!
    const ambiguous = await collectAgentStop({
      selector: "reviewer",
      keep: true,
      registry,
      resolveBackend,
      requestBackend,
    });
    expect(ambiguous).toMatchObject({ ok: false, error: { code: "run_selector_ambiguous" } });
    expect(ambiguous.error.candidates.map((c) => c.agentId)).toEqual(["agent-local-a", "agent-server-b"]);
    expect(stopCalls).toEqual([]);

    // `dure remove reviewer` MUST ALSO refuse as ambiguous and never call the app!
    const requestApp = vi.fn();
    const removeAmbiguous = await collectAgentRemoval({
      selector: "reviewer",
      registry,
      appServer: { port: 1234, token: "tok" },
      requestApp,
      resolveBackend,
      requestBackend,
    });
    expect(removeAmbiguous).toMatchObject({ ok: false, error: { code: "run_selector_ambiguous" } });
    expect(removeAmbiguous.error.candidates.map((c) => c.agentId)).toEqual(["agent-local-a", "agent-server-b"]);
    expect(requestApp).not.toHaveBeenCalled();

    // Now B on devbox was renamed away to "other"; only A on local is "reviewer" -> stops A, never B!
    const requestWhenBRenamed = vi.fn(async (p, req) => {
      if (req.operation === "agent_manager.links") {
        if (p.id === "local") return { result: namesAnswer({ "agent-local-a": "reviewer" })(req) };
        if (p.id === "devbox") return { result: namesAnswer({ "agent-server-b": "other" })(req) };
      }
      return requestBackend(p, req);
    });
    const stopped = await collectAgentStop({
      selector: "reviewer",
      keep: true,
      registry,
      resolveBackend,
      requestBackend: requestWhenBRenamed,
    });
    expect(stopped).toMatchObject({ ok: true, kept: true, agent: { id: "agent-local-a" } });
    expect(stopCalls).toEqual([{ backend: "local", agentId: "agent-local-a" }]);
  });

  it("refuses strict stop/remove/send-keys/switch-account when any in-scope agent is in unread, while exact ID and --backend still work", async () => {
    const a = listedAgent("agent-a", { name: "codex-1", displayName: "old-a", backend: "local" });
    const b = listedAgent("agent-b", { name: "codex-2", displayName: "reviewer", backend: "local" });
    const registry = { state: "available", agents: [a, b] };
    const local = profile("local");
    const requestBackend = vi.fn(async (_p, req) => {
      if (req.operation === "agent_manager.links") {
        return { result: namesAnswer({ "agent-b": "reviewer" }, { unread: ["agent-a"] })(req) };
      }
      if (req.operation === "agent_spawn.list") {
        return { result: { schemaVersion: 1, nextCursor: null, runs: [] } };
      }
      if (req.operation === "agent_runtime.projection.inspect") {
        return { result: runtimeOf(req.body.agentId, { state: "stable" }) };
      }
      if (req.operation === "agent_runtime.stop") {
        return { result: { schemaVersion: 1, stopped: true } };
      }
      throw new Error(`Unexpected ${req.operation}`);
    });

    // Strict stop by name MUST refuse because agent-a was in unread!
    const stopByName = await collectAgentStop({
      selector: "reviewer",
      keep: true,
      registry,
      resolveBackend: async () => local,
      requestBackend,
    });
    expect(stopByName).toMatchObject({ ok: false, error: { code: "agent_list_incomplete" } });

    // Strict remove by name MUST refuse and never call the app!
    const requestApp = vi.fn();
    const removeByName = await collectAgentRemoval({
      selector: "reviewer",
      registry,
      appServer: { port: 1, token: "t" },
      requestApp,
      resolveBackend: async () => local,
      requestBackend,
    });
    expect(removeByName).toMatchObject({ ok: false, error: { code: "agent_list_incomplete" } });
    expect(requestApp).not.toHaveBeenCalled();

    // Strict chooseLiveAgent (send-keys) MUST refuse by name!
    const sendKeysByName = await chooseLiveAgent({
      selector: "reviewer",
      registry,
      strict: true,
      retry: (id) => ["send-keys", id, "C-c"],
      backendOf: async () => local,
      requestBackend,
    });
    expect(sendKeysByName.error?.code).toBe("agent_list_incomplete");

    // Strict resolveRunAgent (switch-account) MUST refuse by name!
    const switchByName = await resolveRunAgent({
      selector: "reviewer",
      registry,
      backend: local,
      requestBackend,
      strict: true,
      retry: (id) => ["runs", "switch-account", id],
    });
    expect(switchByName.error?.code).toBe("agent_list_incomplete");

    // Exact ID STILL succeeds despite agent-a being unread!
    const stopById = await collectAgentStop({
      selector: "agent-b",
      keep: true,
      registry,
      resolveBackend: async () => local,
      requestBackend,
    });
    expect(stopById).toMatchObject({ ok: true, kept: true, agent: { id: "agent-b" } });
  });

  it("refuses strict stop/remove/switch-account on an unlisted Run by name when a listed agent is unread", async () => {
    const listedA = listedAgent("agent-a", { name: "codex-1", displayName: "old-a", backend: "local" });
    const unlistedRun = runOf({ agentId: "agent-unlisted", name: "reviewer" });
    const registry = { state: "available", agents: [listedA] };
    const local = profile("local");
    const requestBackend = vi.fn(async (_p, req) => {
      if (req.operation === "agent_manager.links") {
        return { result: namesAnswer({}, { unread: ["agent-a"] })(req) };
      }
      if (req.operation === "agent_spawn.list") {
        const runs = !req.body.selector || [unlistedRun.name, unlistedRun.agentId, unlistedRun.operationId].includes(req.body.selector)
          ? [unlistedRun]
          : [];
        return { result: { schemaVersion: 1, nextCursor: null, runs } };
      }
      if (req.operation === "agent_runtime.projection.inspect") {
        return { result: runtimeOf(req.body.agentId, { state: "stable" }) };
      }
      if (req.operation === "agent_runtime.stop") {
        return { result: { schemaVersion: 1, stopped: true } };
      }
      throw new Error(`Unexpected ${req.operation}`);
    });

    const stopUnlisted = await collectAgentStop({
      selector: "reviewer",
      keep: true,
      registry,
      resolveBackend: async () => local,
      requestBackend,
    });
    expect(stopUnlisted).toMatchObject({ ok: false, error: { code: "agent_list_incomplete" } });

    const removeUnlisted = await collectAgentRemoval({
      selector: "reviewer",
      registry,
      resolveBackend: async () => local,
      requestBackend,
    });
    expect(removeUnlisted).toMatchObject({ ok: false, error: { code: "agent_list_incomplete" } });

    const switchUnlisted = await resolveRunAgent({
      selector: "reviewer",
      registry,
      backend: local,
      requestBackend,
      strict: true,
      retry: (id) => ["runs", "switch-account", id],
    });
    expect(switchUnlisted.error?.code).toBe("agent_list_incomplete");

    // Exact unlisted Run agentId STILL succeeds despite agent-a being unread.
    const stopByExactId = await collectAgentStop({
      selector: "agent-unlisted",
      keep: true,
      registry,
      resolveBackend: async () => local,
      requestBackend,
    });
    expect(stopByExactId).toMatchObject({ ok: true, kept: true, agent: { id: "agent-unlisted" } });
  });

  it("refuses cross-backend stop by name when local is unreachable, but allows --backend devbox", async () => {
    const localA = listedAgent("agent-local-a", { name: "codex-1", displayName: "old-a", backend: "local" });
    const serverB = listedAgent("agent-server-b", { name: "codex-2", displayName: "reviewer", backend: "devbox" });
    const registry = { state: "available", agents: [localA, serverB] };
    const devbox = profile("devbox");
    const requestBackend = vi.fn(async (_p, req) => {
      if (req.operation === "agent_manager.links") {
        return { result: namesAnswer({ "agent-server-b": "reviewer" })(req) };
      }
      if (req.operation === "agent_spawn.list") return { result: { schemaVersion: 1, nextCursor: null, runs: [] } };
      if (req.operation === "agent_runtime.projection.inspect") return { result: runtimeOf(req.body.agentId, { state: "stable" }) };
      if (req.operation === "agent_runtime.stop") return { result: { schemaVersion: 1, stopped: true } };
      throw new Error(`Unexpected ${req.operation}`);
    });
    const resolveBackend = async (id) => {
      if (id === "devbox") return devbox;
      throw new BackendTransportError("backend_transport_unavailable");
    };

    const unscoped = await collectAgentStop({
      selector: "reviewer",
      keep: true,
      registry,
      resolveBackend,
      requestBackend,
    });
    expect(unscoped).toMatchObject({ ok: false, error: { code: "agent_list_incomplete" } });

    const scoped = await collectAgentStop({
      selector: "reviewer",
      keep: true,
      backendId: "devbox",
      registry,
      resolveBackend,
      requestBackend,
    });
    expect(scoped).toMatchObject({ ok: true, kept: true, agent: { id: "agent-server-b" } });
  });
});

describe("dure remove stale old name and name swap (review point 2)", () => {
  it("never passes an old name to the app when the agent was renamed away, and removes a renamed or swapped agent by exact ID", async () => {
    const a = listedAgent("agent-a", { name: "codex-1", displayName: "alpha" });
    const b = listedAgent("agent-b", { name: "codex-2", displayName: "beta" });
    const registry = { state: "available", agents: [a, b] };
    const local = profile("local");
    const appCalls = [];
    const requestApp = vi.fn(async (_url, init) => {
      const body = JSON.parse(init.body);
      appCalls.push(body);
      return {
        ok: true,
        json: async () => ({
          ok: true,
          agent: { id: body.name },
          stop: { outcome: "stopped", sessionId: "session-1", workspaceId: "workspace-1" },
        }),
      };
    });
    const makeBackend = (map) => vi.fn(async (_p, req) => {
      if (req.operation === "agent_manager.links") return { result: namesAnswer(map)(req) };
      if (req.operation === "agent_spawn.list") return { result: { schemaVersion: 1, nextCursor: null, runs: [] } };
      throw new Error(`Unexpected ${req.operation}`);
    });

    // A renamed from "alpha" to "gamma": `dure remove alpha` MUST NOT call the app!
    const oldResult = await collectAgentRemoval({
      selector: "alpha",
      registry,
      appServer: { port: 1234, token: "tok" },
      requestApp,
      resolveBackend: async () => local,
      requestBackend: makeBackend({ "agent-a": "gamma", "agent-b": "beta" }),
    });
    expect(oldResult.ok).toBe(false);
    expect(appCalls).toEqual([]);

    // `dure remove gamma` sends A's exact ID to the app!
    const newResult = await collectAgentRemoval({
      selector: "gamma",
      registry,
      appServer: { port: 1234, token: "tok" },
      requestApp,
      resolveBackend: async () => local,
      requestBackend: makeBackend({ "agent-a": "gamma", "agent-b": "beta" }),
    });
    expect(newResult.ok).toBe(true);
    expect(appCalls).toEqual([{ name: "agent-a", confirm: true }]);

    // Swap A and B ("alpha" <-> "beta"): `dure remove alpha` sends B's exact ID!
    appCalls.length = 0;
    const swapResult = await collectAgentRemoval({
      selector: "alpha",
      registry,
      appServer: { port: 1234, token: "tok" },
      requestApp,
      resolveBackend: async () => local,
      requestBackend: makeBackend({ "agent-a": "beta", "agent-b": "alpha" }),
    });
    expect(swapResult.ok).toBe(true);
    expect(appCalls).toEqual([{ name: "agent-b", confirm: true }]);
  });
});

describe("other commands reading current backend names (review point 3)", () => {
  it("channel post --mention and channel read use backend kept names", async () => {
    const a = listedAgent("agent-a", { name: "codex-1", displayName: "old-a" });
    const registry = { state: "available", agents: [a] };
    const backend = profile("local");
    const posted = [];
    const requestBackend = vi.fn(async (_p, req) => {
      if (req.operation === "agent_manager.links") {
        return { result: namesAnswer({ "agent-a": "New Author" })(req) };
      }
      if (req.operation === "team.personal_query") {
        if (req.body.query.read === "conversations") {
          return {
            result: {
              schemaVersion: 1,
              answer: {
                answer: "conversations",
                with: {
                  items: [{
                    conversation: { id: "ch-1", kind: "channel", visibility: "open", name: "general", lastSeq: 1 },
                    lastReadSeq: 0,
                    unread: 0,
                    mentions: 0,
                  }],
                },
              },
            },
          };
        }
        if (req.body.query.read === "messages") {
          return {
            result: {
              schemaVersion: 1,
              answer: {
                answer: "messages",
                with: {
                  messages: [{ seq: 1, author: "p-a", body: "hello", createdAtMs: 1000 }],
                },
              },
            },
          };
        }
      }
      if (req.operation === "team.personal_agents") {
        return { result: { schemaVersion: 1, agents: [{ agentId: "agent-a", principal: "p-a" }] } };
      }
      if (req.operation === "team.personal_command") {
        posted.push(req.body.command);
        if (req.body.command.do === "mark_read") {
          return { result: { schemaVersion: 1, answer: { answer: "marked_read", with: {} } } };
        }
        return { result: { schemaVersion: 1, answer: { answer: "posted", with: { seq: 2 } } } };
      }
      throw new Error(`Unexpected ${req.operation}`);
    });
    const out = [];
    const err = [];
    const run = (args) => runChannelCommand(args, {
      resolveBackend: async () => backend,
      requestBackend,
      loadRegistry: () => registry,
      environment: {},
      output: (line) => out.push(line),
      errorOutput: (line) => err.push(line),
    });

    // Mention by new name succeeds and resolves principal p-a.
    expect(await run(["post", "general", "hi", "--mention", "New Author"])).toBe(0);
    expect(posted.at(-1)).toMatchObject({ do: "post", mentions: ["p-a"] });

    // Mention by stale old name is refused.
    err.length = 0;
    expect(await run(["post", "general", "hi", "--mention", "old-a"])).toBe(2);
    expect(err[0]).toContain("No agent old-a");

    // Reading messages prints the backend's current author name.
    out.length = 0;
    expect(await run(["read", "general", "--last", "5"])).toBe(0);
    expect(out.join("\n")).toContain("New Author");
  });

  it("run --parent and manager moves (dure runs parent) use backend kept names", async () => {
    const worker = listedAgent("agent-worker", { name: "codex-1", displayName: "old-worker" });
    const lead = listedAgent("agent-lead", { name: "codex-2", displayName: "old-lead" });
    const registry = { state: "available", agents: [worker, lead] };
    const backend = profile("local");
    const requestBackend = vi.fn(async (_p, req) => {
      if (req.operation === "agent_manager.links") {
        return { result: namesAnswer({ "agent-worker": "Renamed Worker", "agent-lead": "Renamed Lead" })(req) };
      }
      if (req.operation === "agent_manager.choose") {
        const known = new Set(["agent-worker", "agent-lead"]);
        if (req.body.agentIds.some((id) => !known.has(id))) {
          throw new BackendTransportError("backend_transport_remote_error", {
            details: { code: "agent_manager_agent_not_found", disposition: "terminal" },
          });
        }
        return {
          result: {
            schemaVersion: 1,
            managerChoice: req.body.managerChoice,
            agents: req.body.agentIds.map((agentId) => ({ agentId, changed: true })),
          },
        };
      }
      throw new Error(`Unexpected ${req.operation}`);
    });

    // `dure run --parent "Renamed Lead"` resolves to agent-lead; old name fails.
    const parent = await resolveRunParentAcrossBackends(
      { selector: "Renamed Lead", registry, backend, environment: {} },
      { requestBackend },
    );
    expect(parent).toMatchObject({ source: "explicit", parent: { agentId: "agent-lead" } });
    await expect(resolveRunParentAcrossBackends(
      { selector: "old-lead", registry, backend, environment: {} },
      { requestBackend },
    )).rejects.toMatchObject({ code: "run_parent_not_found" });

    // `dure runs parent "Renamed Worker" --under "Renamed Lead"` moves agent-worker under agent-lead.
    const moved = await collectAgentManagerChoice({
      selectors: ["Renamed Worker"],
      parent: "Renamed Lead",
      registry,
      backend,
      requestBackend,
    });
    expect(moved).toMatchObject({
      ok: true,
      managerChoice: { agentId: "agent-lead" },
      parent: { agentId: "agent-lead", name: "Renamed Lead" },
      agents: [{ agentId: "agent-worker", name: "Renamed Worker", changed: true }],
    });

    // Old name is not resolved to agent-worker by manager move.
    const movedOld = await collectAgentManagerChoice({
      selectors: ["old-worker"],
      parent: "Renamed Lead",
      registry,
      backend,
      requestBackend,
    });
    expect(movedOld).toMatchObject({ ok: false, error: { code: "agent_manager_agent_not_found" } });
  });

  it("dure transcript resolves listed agents by backend kept name and rejects stale old name", async () => {
    const a = listedAgent("agent-a", { name: "codex-1", displayName: "old-a" });
    const registry = { state: "available", agents: [a] };
    const backend = profile("local");
    const requestBackend = vi.fn(async (_p, req) => ({ result: namesAnswer({ "agent-a": "Fresh Transcript" })(req) }));

    const byNew = await resolveListedTranscriptAgent(registry, "Fresh Transcript", {
      backendOf: async () => backend,
      requestBackend,
    });
    expect(byNew.agent?.id).toBe("agent-a");

    const byOld = await resolveListedTranscriptAgent(registry, "old-a", {
      backendOf: async () => backend,
      requestBackend,
    });
    expect(byOld.agent).toBeUndefined();
  });

  it("dure whoami and dure whoami --agent use backend kept names", async () => {
    const a = listedAgent("agent-a", { name: "codex-1", displayName: "old-a", sessionId: "session-a" });
    const registry = { state: "available", agents: [a] };
    const backend = profile("local");
    const requestBackend = vi.fn(async (_p, req) => ({ result: namesAnswer({ "agent-a": "Whoami New" })(req) }));
    const writes = [];
    const spy = vi.spyOn(process.stdout, "write").mockImplementation((chunk) => {
      writes.push(String(chunk));
      return true;
    });
    try {
      // `dure whoami --agent "Whoami New"` succeeds and prints "Whoami New".
      await runWhoamiCommand({ agent: "Whoami New" }, {
        loadRegistry: () => registry,
        fail: (msg) => { throw new Error(msg); },
        environment: {},
        backendOf: async () => backend,
        requestBackend,
      });
      expect(writes.join("")).toBe("Whoami New\n");

      // `dure whoami --agent old-a` fails as unregistered.
      await expect(runWhoamiCommand({ agent: "old-a" }, {
        loadRegistry: () => registry,
        fail: (msg) => { throw new Error(msg); },
        environment: {},
        backendOf: async () => backend,
        requestBackend,
      })).rejects.toThrow("dure_whoami_explicit_agent_unregistered");

      // `dure whoami` inside the agent's own shell prints "Whoami New".
      writes.length = 0;
      await runWhoamiCommand({}, {
        loadRegistry: () => registry,
        fail: (msg) => { throw new Error(msg); },
        environment: { HMUX_SESSION_ID: "session-a", HMUX_WORKSPACE_ID: "workspace-1" },
        callerBackend: async () => backend,
        requestBackend,
      });
      expect(writes.join("")).toBe("Whoami New\n");

      // `dure whoami --agent <exact-id>` also prints the backend's kept name, not stale agents.json.
      writes.length = 0;
      await runWhoamiCommand({ agent: "agent-a" }, {
        loadRegistry: () => registry,
        fail: (msg) => { throw new Error(msg); },
        environment: {},
        backendOf: async () => backend,
        requestBackend,
      });
      expect(writes.join("")).toBe("Whoami New\n");

      // `dure whoami` by worktree and `--strict-session` also print the backend's kept name.
      const withWorktree = { state: "available", agents: [{ ...a, kind: "pty", worktree: "/repo/wt-a" }] };
      writes.length = 0;
      await runWhoamiCommand({}, {
        loadRegistry: () => withWorktree,
        fail: (msg) => { throw new Error(msg); },
        environment: {},
        cwd: "/repo/wt-a",
        backendOf: async () => backend,
        requestBackend,
      });
      expect(writes.join("")).toBe("Whoami New\n");

      writes.length = 0;
      await runWhoamiCommand({ strictSession: "session-a" }, {
        loadRegistry: () => withWorktree,
        fail: (msg) => { throw new Error(msg); },
        environment: {},
        backendOf: async () => backend,
        requestBackend,
      });
      expect(writes.join("")).toBe("Whoami New\n");
    } finally {
      spy.mockRestore();
    }

    // Unlisted caller preserves Run's `givenName`.
    const unlisted = sendBackend({
      runs: [runOf({ agentId: "agent-unlisted", name: "codex-9", givenName: "Unlisted New" })],
    });
    const who = await callerAgent({
      loadRegistry: () => undefined,
      environment: { DURE_AGENT_ID: "agent-unlisted" },
      callerBackend: async () => unlisted.backend,
      requestBackend: unlisted.requestBackend,
    });
    expect(who.agents[0]).toMatchObject({ id: "agent-unlisted", displayName: "Unlisted New" });
  });

  it("dure wait --children finds a renamed parent and rejects its stale old name", async () => {
    const parent = listedAgent("agent-parent", { name: "codex-1", displayName: "old-parent", chat: true });
    const registry = { state: "available", agents: [parent] };
    const backend = profile("local");
    const requestBackend = vi.fn(async (_p, req) => {
      if (req.operation === "agent_manager.links") {
        return { result: namesAnswer({ "agent-parent": "New Parent" })(req) };
      }
      if (req.operation === "agent_spawn.list") {
        return { result: { schemaVersion: 1, nextCursor: null, runs: [] } };
      }
      if (req.operation === "agent_runtime.projection.inspect") {
        return { result: runtimeOf(req.body.agentId, { state: "stable" }) };
      }
      throw new Error(`Unexpected ${req.operation}`);
    });
    const readChildren = vi.fn(async () => ({
      children: [{ agentId: "agent-child-1", name: "child-1", state: "turn_completed", turnCompletedCount: 1 }],
      complete: true,
    }));

    const byNew = await collectWait(parseWaitArguments(["--children", "all", "New Parent", "--timeout", "0"]), {
      registry,
      backend,
      runBackend: async () => backend,
      agentBackend: async () => backend,
      requestBackend,
      readChildren,
    });
    expect(byNew.target.parent).toEqual({ agentId: "agent-parent" });
    expect(readChildren).toHaveBeenCalled();

    // Stale old name must NOT fall through to registryParent on the old list!
    const byOld = await collectWait(parseWaitArguments(["--children", "all", "old-parent", "--timeout", "0"]), {
      registry,
      backend,
      runBackend: async () => backend,
      agentBackend: async () => backend,
      requestBackend,
      readChildren,
    });
    expect(byOld.exitCode).toBe(2);
    expect(byOld.error?.code).toBe("run_parent_not_found");
  });

  it("dure hmux rehost finds a renamed agent by its current name and rejects its old name", async () => {
    const a = listedAgent("agent-a", { name: "codex-1", displayName: "old-a" });
    const registry = { state: "available", agents: [a] };
    const backend = profile("local");
    const requestBackend = vi.fn(async (_p, req) => {
      if (req.operation === "agent_manager.links") {
        return { result: namesAnswer({ "agent-a": "Fresh Rehost" })(req) };
      }
      if (req.operation === "agent_runtime.projection.inspect") {
        return { result: runtimeOf("agent-a", { state: "unmanaged" }) };
      }
      if (req.operation === "agent_spawn.list") {
        return { result: { schemaVersion: 1, nextCursor: null, runs: [] } };
      }
      throw new Error(`Unexpected ${req.operation}`);
    });

    const byOld = await collectManagedRehostPreview({
      opts: { name: "old-a", rest: ["rehost", "old-a"] },
      registry,
      resolveBackend: async () => backend,
      requestBackend,
    });
    expect(byOld).toMatchObject({ ok: false, error: { code: "rehost_name_not_found" } });

    const byNew = await collectManagedRehostPreview({
      opts: { name: "Fresh Rehost", rest: ["rehost", "Fresh Rehost"] },
      registry,
      resolveBackend: async () => backend,
      requestBackend,
    });
    expect(byNew.agentId).toBe("agent-a");
    expect(byNew.agentName).toBe("Fresh Rehost");
  });
});

describe("send-keys IDs/panes and dure logs without a running backend (review point 5)", () => {
  it("never refuses a saved pane ID, exact ID, or ID beginning for strict send-keys when the backend is unreachable", async () => {
    const a = listedAgent("agent-abcdef1234567890abcdef1234567890", { name: "worker", displayName: "Phone messages" });
    const registry = {
      state: "available",
      agents: [a],
      clientPresentation: savedClientPresentation([savedPane("pane-xyz", { agentId: a.id })]),
    };
    const backendOf = vi.fn(async () => {
      throw new BackendTransportError("backend_transport_unavailable");
    });

    // Exact ID: no backend call at all, succeeds.
    expect((await chooseLiveAgent({
      selector: a.id, registry, strict: true, backendOf, retry: (id) => ["send-keys", id, "C-c"],
    })).agent?.id).toBe(a.id);
    expect(backendOf).not.toHaveBeenCalled();

    // Saved pane ID: no backend call at all, succeeds.
    expect((await chooseLiveAgent({
      selector: "pane-xyz", registry, strict: true, backendOf, retry: (id) => ["send-keys", id, "C-c"],
    })).agent?.id).toBe(a.id);
    expect(backendOf).not.toHaveBeenCalled();

    // Beginning of an ID: succeeds even though backend is unreachable!
    expect((await chooseLiveAgent({
      selector: "agent-abcdef", registry, strict: true, backendOf, retry: (id) => ["send-keys", id, "C-c"],
    })).agent?.id).toBe(a.id);

    // Name (plain words) STILL refuses when backend is unreachable!
    expect((await chooseLiveAgent({
      selector: "Phone messages", registry, strict: true, backendOf, retry: (id) => ["send-keys", id, "C-c"],
    })).error?.code).toBe("agent_list_incomplete");
  });

  it("listedOnly selection (dure logs) returns immediately with no backend recorded, and reads kept names when one runs", async () => {
    const a = listedAgent("agent-log1", { name: "worker", displayName: "old-log" });
    const registry = { state: "available", agents: [a] };
    const requestBackend = vi.fn();

    // No backend recorded (recordedAgentBackend returns null): zero RPCs, selects immediately.
    const offline = await chooseLiveAgent({
      selector: "old-log",
      registry,
      listedOnly: true,
      backendOf: async () => null,
      requestBackend,
      retry: (id) => ["logs", id],
    });
    expect(offline.agent?.id).toBe("agent-log1");
    expect(requestBackend).not.toHaveBeenCalled();

    // Running backend: finds by new name.
    const backend = profile("local");
    const online = await chooseLiveAgent({
      selector: "Renamed Log",
      registry,
      listedOnly: true,
      backendOf: async () => backend,
      requestBackend: async (_p, req) => ({ result: namesAnswer({ "agent-log1": "Renamed Log" })(req) }),
      retry: (id) => ["logs", id],
    });
    expect(online.agent?.id).toBe("agent-log1");
  });

  it("listedNow is idempotent on an already-refreshed registry and does not leak state across separate calls", async () => {
    const a = listedAgent("agent-idem1", { name: "codex-1", displayName: "old" });
    const registry = { state: "available", agents: [a] };
    const backend = profile("local");
    const request1 = vi.fn(async (_p, req) => ({ result: namesAnswer({ "agent-idem1": "First" })(req) }));
    const now1 = await listedNow({ registry, selector: "First", backend, requestBackend: request1 });
    expect(request1).toHaveBeenCalledTimes(1);
    // Second call on the already-refreshed registry makes no second request.
    await listedNow({ registry: now1, selector: "First", backend, requestBackend: request1 });
    expect(request1).toHaveBeenCalledTimes(1);
    expect(unconfirmedNameBackend(now1)).toBeNull();

    // Separate call on the original registry object sees fresh backend answers (no stale global cache).
    const request2 = vi.fn(async (_p, req) => ({ result: namesAnswer({ "agent-idem1": "Second" })(req) }));
    const now2 = await listedNow({ registry, selector: "Second", backend, requestBackend: request2 });
    expect(request2).toHaveBeenCalledTimes(1);
    expect(now2.agents[0].displayName).toBe("Second");
  });
});
