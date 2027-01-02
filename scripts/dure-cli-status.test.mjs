import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";
import {
  collectStatusReport,
  formatStatusReport,
  parseStatusArguments,
  runStatusCommand,
} from "../cli/lib/status-command.mjs";
import { hmuxSession, installHmuxStub, runSessionCli, writeRegistry } from "./lib/dure-session-test-fixture.mjs";

const roots = [];
afterEach(() => {
  for (const root of roots.splice(0)) fs.rmSync(root, { recursive: true, force: true });
});

const T0 = 1_700_000_000_000;

function makeSession({
  id = "session-1",
  workspaceId = "ws-1",
  provider = "claude",
  liveness = "alive",
  activity = "waiting",
  attention = "none",
  inputReason,
  turnFailure,
  startupGate,
  backgroundWork,
  compactingSinceMs,
  progress,
  semanticIdleMs,
  heldPrompts = null,
  folderQuestion = null,
  recoveryWaits = [],
  limitStop = null,
  resting = null,
  chatRuntime = null,
  agentId,
  agentName,
  project = null,
  failure = null,
} = {}) {
  const agents = agentId
    ? [{ id: agentId, name: agentName ?? agentId, displayName: agentName ?? agentId, ...(project ? { project } : {}) }]
    : [];
  const runtimeState = liveness === "alive" && !chatRuntime
    ? {
      lifecycle: "running",
      activity,
      attention,
      attentionId: attention === "none" ? null : "att-1",
      ...(inputReason ? { inputReason } : {}),
      ...(turnFailure ? { turnFailure } : {}),
      ...(startupGate ? { startupGate } : {}),
      ...(backgroundWork ? { backgroundWork: true } : {}),
      ...(compactingSinceMs !== undefined ? { compactingSinceMs } : {}),
      ...(progress ? { progress } : {}),
    }
    : null;
  return {
    sessionId: id,
    workspaceId,
    provider: { id: provider, pid: 1001 },
    liveness: { state: liveness, health: liveness === "alive" ? "healthy" : "exited", observedAtMs: T0 },
    runtime: {
      ...(runtimeState ? { agentRuntimeState: runtimeState } : {}),
      ...(semanticIdleMs !== undefined ? { semanticIdleMs: String(semanticIdleMs) } : {}),
    },
    heldPrompts,
    folderQuestion,
    recoveryWaits,
    limitStop,
    resting,
    chatRuntime,
    failure,
    clientProjection: { state: "current", agents },
    backendProjection: null,
  };
}

describe("parseStatusArguments", () => {
  it("accepts supported options and rejects unknown flags or positionals", () => {
    expect(parseStatusArguments([])).toMatchObject({
      help: false, backendSpecified: false, alive: false, hideProvider: [], json: false,
    });
    expect(parseStatusArguments(["--backend", "build", "--alive", "--hide-provider", "cursor", "--json"]))
      .toMatchObject({ backend: "build", backendSpecified: true, alive: true, hideProvider: ["cursor"], json: true });
    expect(parseStatusArguments(["--help"])).toEqual({ help: true });
    expect(() => parseStatusArguments(["extra"])).toThrow(/takes no positional arguments/);
    expect(() => parseStatusArguments(["--deadline-ms", "0"])).toThrow(/--deadline-ms/);
    expect(() => parseStatusArguments(["--unknown"])).toThrow();
  });
});

describe("collectStatusReport and formatStatusReport", () => {
  it("aggregates agents across backends with parent/child waits, person waits, limits, and remote links", async () => {
    const localSessions = [
      makeSession({ id: "s-lead", agentId: "agent-lead1111", agentName: "lead", project: "dure", activity: "waiting", semanticIdleMs: 120_000 }),
      makeSession({ id: "s-w1", agentId: "agent-work1111", agentName: "worker-1", project: "dure", activity: "working", progress: { report: { phase: "tool_running" }, progress_unconfirmed: false } }),
      makeSession({ id: "s-w2", agentId: "agent-work2222", agentName: "worker-2", project: "dure", attention: "approval_required" }),
      makeSession({
        id: "s-rev", agentId: "agent-rev3333", agentName: "reviewer", project: "dure",
        activity: "waiting", semanticIdleMs: 240_000,
      }),
      makeSession({
        id: "s-draft", agentId: "agent-drft4444", agentName: "drafter",
        attention: "input_required", inputReason: "held_prompts",
        heldPrompts: { count: 3, sinceMs: T0 - 420_000 },
      }),
      makeSession({
        id: "s-lim", agentId: "agent-lim5555", agentName: "limited",
        attention: "error", turnFailure: "rate_limit",
        recoveryWaits: [{ agentId: "agent-lim5555", resumeAtMs: T0 + 1_800_000 }],
      }),
      makeSession({
        id: "s-rest", liveness: "exited",
        resting: { agentId: "agent-rest6666", name: "sleeper", sinceMs: T0 - 7_200_000 },
      }),
    ];
    const remoteSessions = [
      makeSession({
        id: "s-rem", agentId: "agent-rem7777", agentName: "builder", project: "dure",
        chatRuntime: {
          agentId: "agent-rem7777", name: "builder", lifecycle: "running", activity: "working",
          attention: "none", queuedInputs: { count: 2, sinceMs: T0 - 1_200_000, turnCompletedWhileWaiting: true },
        },
      }),
    ];

    const localProfile = {
      profile: { id: "local", transport: { kind: "local" }, expected: { capabilities: ["agent_manager.v1", "agent_manager.servers.v1", "client_link.v1"] } },
      transportOptions: {},
    };
    const buildProfile = {
      profile: { id: "build-box", transport: { kind: "ssh" }, expected: { capabilities: ["agent_manager.v1"] } },
      transportOptions: {},
    };

    const requestBackend = vi.fn(async (profile, req) => {
      if (req.operation === "agent_manager.links" && profile.id === "local" && !req.body.profileId) {
        return {
          result: {
            schemaVersion: 1,
            unread: [],
            links: [
              { agentId: "agent-work1111", runParent: { agentId: "agent-lead1111" } },
              { agentId: "agent-work2222", managerChoice: { agentId: "agent-lead1111" } },
            ],
          },
        };
      }
      if (req.operation === "agent_manager.links" && profile.id === "local" && req.body.profileId === "build-box") {
        return {
          result: {
            schemaVersion: 1,
            unread: [],
            links: [{ agentId: "agent-rem7777", runParent: { agentId: "agent-lead1111" } }],
          },
        };
      }
      if (req.operation === "agent_manager.links" && profile.id === "build-box") {
        return { result: { schemaVersion: 1, unread: [], links: [] } };
      }
      if (req.operation === "client_link.consents") {
        return {
          result: {
            schemaVersion: 1,
            consents: [
              {
                holds: true,
                consent: { profileId: "build-box" },
                link: {
                  phase: "reading",
                  held: 2,
                  delivered: 10,
                  notDelivered: 0,
                  lastReadAtMs: T0 - 5_000,
                  waiting: [{ agentId: "agent-rev3333", name: "reviewer", count: 2, oldestSentAtMs: T0 - 360_000 }],
                },
              },
              {
                holds: true,
                consent: { profileId: "gpu-box" },
                link: { phase: "parked", loginDenied: true, lastFailure: "unreachable", held: 0, delivered: 0, notDelivered: 0, waiting: [] },
              },
            ],
          },
        };
      }
      throw new Error(`unexpected op ${req.operation}`);
    });

    const collect = vi.fn(async ({ backend }) => {
      if (backend?.profile?.id === "local") {
        return {
          kind: "dure.sessions.list", complete: true, inventoryComplete: true, observationComplete: true,
          aliveComplete: true, partial: false, durationMs: 5, limits: {}, truncation: { items: false, omittedCount: 0 },
          sessions: localSessions,
        };
      }
      if (backend?.profile?.id === "build-box") {
        return {
          kind: "dure.sessions.list", complete: true, inventoryComplete: true, observationComplete: true,
          aliveComplete: true, partial: false, durationMs: 10, limits: {}, truncation: { items: false, omittedCount: 0 },
          sessions: remoteSessions,
        };
      }
      return { kind: "dure.sessions.error", durationMs: 2, error: { code: "ssh_unreachable", message: "connection refused" } };
    });

    const report = await collectStatusReport(parseStatusArguments([]), {
      collect,
      resolveBackend: async (id) => (id === "local" ? localProfile : id === "build-box" ? buildProfile : { error: { code: "ssh_unreachable" } }),
      localBackend: localProfile,
      loadCatalog: () => ({
        profiles: [
          { id: "local", transport: { kind: "local" } },
          { id: "build-box", transport: { kind: "ssh" } },
          { id: "gpu-box", transport: { kind: "ssh" } },
        ],
      }),
      requestBackend,
      now: () => T0,
    });

    expect(report.exitCode).toBe(0);
    expect(report.apiVersion).toBe("dure.status/v1");
    expect(report.complete).toBe(false);

    const byId = new Map(report.agents.map((a) => [a.agentId, a]));
    // Lead is idle itself, so it reports waiting on its 3 active children (2 local + 1 remote!).
    expect(byId.get("agent-lead1111")).toMatchObject({
      status: "waiting",
      waitsFor: { kind: "children", count: 3, from: ["worker-1", "worker-2", "builder"] },
    });
    expect(byId.get("agent-lead1111").oneLine).toContain("waiting on 3 children: worker-1 (working), worker-2 (needs approval), builder (working)");
    expect(byId.get("agent-work2222")).toMatchObject({
      status: "needs_attention",
      parentAgentId: "agent-lead1111",
      waitsFor: { kind: "person", summary: "approval", from: ["person"] },
    });
    expect(byId.get("agent-rev3333")).toMatchObject({
      status: "waiting",
      waitsFor: { kind: "remote_messages", from: ["build-box"], count: 2 },
    });
    expect(byId.get("agent-drft4444").oneLine).toContain("unsent draft holding 3 messages");
    expect(byId.get("agent-lim5555")).toMatchObject({ status: "waiting", waitsFor: { kind: "limit", from: ["provider"] } });
    expect(byId.get("agent-rest6666")).toMatchObject({ status: "resting", oneLine: "resting (2h)" });
    expect(byId.get("agent-rem7777")).toMatchObject({
      backendProfileId: "build-box",
      parentAgentId: "agent-lead1111",
      parentBackendProfileId: "local",
      waitsFor: { kind: "messages", count: 2 },
    });

    const text = formatStatusReport(report, { nowMs: T0 });
    expect(text).toContain("[local]");
    expect(text).toContain("  dure/lead [");
    expect(text).toContain("    dure/worker-1 [");
    expect(text).toContain("    dure/worker-2 [");
    expect(text).toContain("[build-box]");
    expect(text).toContain("under local/lead");
    expect(text).toContain("Remote links:");
    expect(text).toContain("build-box: 2 messages waiting for reviewer");
    expect(text).toContain("gpu-box: parked — SSH login denied");
    expect(text).toContain("Backend gpu-box unavailable: ssh_unreachable");
  });

  it("excludes resting and exited agents with --alive and scopes to one backend with --backend", async () => {
    const collect = vi.fn(async () => ({
      kind: "dure.sessions.list", complete: true, inventoryComplete: true, observationComplete: true,
      aliveComplete: true, partial: false, durationMs: 1, limits: {}, truncation: { items: false, omittedCount: 0 },
      sessions: [
        makeSession({ id: "s1", agentId: "agent-live1111", agentName: "live", activity: "working" }),
        makeSession({ id: "s2", liveness: "exited", resting: { agentId: "agent-rest2222", name: "rest", sinceMs: T0 - 60_000 } }),
      ],
    }));
    const output = vi.fn();
    const code = await runStatusCommand(["--backend", "build", "--alive", "--json"], {
      collect,
      resolveBackend: async (id) => ({ profile: { id, expected: { capabilities: [] } }, transportOptions: {} }),
      output,
    });
    expect(code).toBe(0);
    const report = JSON.parse(output.mock.calls[0][0]);
    expect(report.backends).toHaveLength(1);
    expect(report.agents.map((a) => a.agentId)).toEqual(["agent-live1111"]);
  });

  it("serves dure status --help without reading registry or running Hmux, and lists local sessions end-to-end", () => {
    const root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-status-cli-"));
    roots.push(root);
    const marker = path.join(root, "hmux-ran");
    const session = hmuxSession(1, {
      agentRuntimeState: {
        terminal_epoch: "terminal-1", revision: "2", observed_through_output_seq: "12",
        lifecycle: "running", activity: "working", attention: "approval_required", attention_id: "att-1",
        source: "provider_event", turn_completed_count: "0",
      },
    });
    const hmux = installHmuxStub(root, session, { markerPath: marker });
    const registryPath = path.join(root, "agents.json");
    fs.writeFileSync(registryPath, "not json", { mode: 0o600 });

    for (const args of [["status", "--help"], ["help", "status"]]) {
      const help = runSessionCli(root, hmux, args);
      expect(help).toMatchObject({ status: 0, stderr: "" });
      expect(help.stdout).toContain("Usage:\n  dure status");
      expect(fs.existsSync(marker)).toBe(false);
    }

    writeRegistry(root, [{
      id: "agent-1", name: "worker", project: "demo", sessionId: "session-1", provider: "codex", kind: "pty",
      runtimeBinding: {
        runtime: "hmux_managed_v1", source: "local", hostId: "local",
        sessionId: "session-1", workspaceId: "workspace-1",
        runnerPrincipal: "runner", runnerInstance: "instance", channelEpoch: "1",
        hostInstanceId: "host-1", terminalEpoch: "terminal-1",
      },
    }]);
    const live = runSessionCli(root, hmux, ["status"]);
    expect(live.status, live.stderr).toBe(0);
    expect(live.stdout).toContain("demo/worker");
    expect(live.stdout).toContain("waiting for approval from person");

    const json = runSessionCli(root, hmux, ["status", "--json"]);
    expect(json.status, json.stderr).toBe(0);
    expect(JSON.parse(json.stdout)).toMatchObject({
      apiVersion: "dure.status/v1",
      agents: [{ agentId: "agent-1", status: "needs_attention", waitsFor: { kind: "person", summary: "approval", from: ["person"] } }],
    });

    // Prototype properties on `dure help <word>` never print native functions.
    const protoHelp = runSessionCli(root, hmux, ["help", "toString"]);
    expect(protoHelp.status).toBe(0);
    expect(protoHelp.stdout).not.toContain("[native code]");
    expect(protoHelp.stdout).toContain("Usage:");
  });

  it("handles corrupt backend catalogs, cross-host own managerChoice precedence, sameBackendAs aliases, and 3-level trees", async () => {
    // 1. Corrupt backend catalog returns a clean dure.status.error instead of throwing.
    const output = vi.fn();
    const stderr = vi.fn();
    const errCode = await runStatusCommand([], {
      collect: vi.fn(async ({ backend }) => ({
        kind: "dure.sessions.error",
        error: { code: backend.error.code, message: backend.error.message },
      })),
      resolveBackend: vi.fn(),
      loadCatalog: () => { throw Object.assign(new Error("bad profiles"), { code: "backend_profiles_invalid" }); },
      output,
      stderr,
    });
    expect(errCode).toBe(2);
    expect(stderr.mock.calls.join("")).toContain("bad profiles");

    // 2. Cross-host own.managerChoice overrides local serverEntry.runParent, and 3-level trees propagate regardless of order.
    const localProfile = {
      profile: { id: "local", transport: { kind: "local" }, expected: { capabilities: ["agent_manager.v1", "agent_manager.servers.v1"] } },
      transportOptions: {},
    };
    const remoteProfile = {
      profile: { id: "build-box", transport: { kind: "ssh" }, expected: { capabilities: ["agent_manager.v1"] } },
      transportOptions: {},
    };
    const requestBackend = vi.fn(async (profile, req) => {
      if (profile.id === "local" && !req.body.profileId) {
        return {
          result: {
            schemaVersion: 1, unread: [],
            links: [
              { agentId: "agent-mid2222", runParent: { agentId: "agent-top1111" } },
              { agentId: "agent-leaf3333", runParent: { agentId: "agent-mid2222" } },
            ],
          },
        };
      }
      if (profile.id === "local" && req.body.profileId === "build-box") {
        return {
          result: {
            schemaVersion: 1, unread: [],
            links: [{ agentId: "agent-rem1111", runParent: { agentId: "agent-top1111" } }],
          },
        };
      }
      // Remote backend explicitly moved agent-rem1111 to top-level.
      return {
        result: {
          schemaVersion: 1, unread: [],
          links: [{ agentId: "agent-rem1111", managerChoice: { topLevel: true } }],
        },
      };
    });
    const collect = vi.fn(async ({ backend }) => ({
      kind: "dure.sessions.list", complete: true, inventoryComplete: true, observationComplete: true,
      aliveComplete: true, partial: false, durationMs: 1, limits: {}, truncation: { items: false, omittedCount: 0 },
      // Deliberately place grandparent BEFORE intermediate parent so single-pass would fail.
      sessions: backend.profile.id === "local"
        ? [
          makeSession({ id: "s-top", agentId: "agent-top1111", agentName: "grandparent", activity: "waiting" }),
          makeSession({ id: "s-mid", agentId: "agent-mid2222", agentName: "parent", activity: "waiting" }),
          makeSession({ id: "s-leaf", agentId: "agent-leaf3333", agentName: "leaf", activity: "working" }),
        ]
        : [makeSession({ id: "s-rem", agentId: "agent-rem1111", agentName: "detached", activity: "working" })],
    }));

    const report = await collectStatusReport(parseStatusArguments([]), {
      collect,
      resolveBackend: async (id) => (id === "local" ? localProfile : remoteProfile),
      localBackend: localProfile,
      loadCatalog: () => ({ profiles: [{ id: "local", transport: { kind: "local" } }, { id: "build-box", transport: { kind: "ssh" } }] }),
      requestBackend,
      now: () => T0,
    });
    const byId = new Map(report.agents.map((a) => [a.agentId, a]));
    expect(byId.get("agent-rem1111").parentAgentId).toBeNull();
    expect(byId.get("agent-mid2222")).toMatchObject({ status: "waiting", waitsFor: { kind: "children", from: ["leaf"] } });
    expect(byId.get("agent-top1111")).toMatchObject({ status: "waiting", waitsFor: { kind: "children", from: ["parent"] } });

    // 3. formatStatusReport still emits agents attributed to a sameBackendAs alias profile.
    const aliasText = formatStatusReport({
      observedAtMs: T0,
      backends: [
        { backendProfileId: "primary", status: "ok" },
        { backendProfileId: "alias", status: "ok", sameBackendAs: "primary" },
      ],
      agents: [{
        backendProfileId: "alias", agentId: "agent-a1", sessionId: "s-a1", workspaceId: "ws-1",
        name: "aliased", project: null, provider: "claude", runtime: "terminal", liveness: "alive",
        parentAgentId: null, parentBackendProfileId: null, status: "working", oneLine: "working", waitsFor: null,
      }],
      links: [],
    });
    expect(aliasText).toContain("aliased");
  });
});
