import { existsSync, mkdtempDisposableSync, readFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";
import { liveAgentNames } from "../cli/lib/live-agent-names.mjs";
import { collectAgentRun, formatAgentRun } from "../cli/lib/agent-run.mjs";
import { canonicalNativeReceipt, request, succeededNativeReceipt } from "./fixtures/agent-spawn-receipts.mjs";
import { hmuxSession, installRemoteBackendFixture, runSessionCli } from "./lib/dure-session-test-fixture.mjs";

function chat(index, name, overrides = {}) {
  return hmuxSession(index, { chatRuntime: {
    agentId: `agent-${index}`, name, interactionSessionId: `chat-${index}`, timelineEpoch: "timeline",
    lifecycle: "running", activity: "waiting", attention: "none", turnCompletedSequence: "4",
    executionProfile: { kind: "provider_default" }, ...overrides,
  } });
}

const failed = { attention: "error", attentionId: "error-1", turnFailure: "rate_limit" };

const afterEachTemp = [];
afterEach(() => { for (const temp of afterEachTemp.splice(0)) temp.remove(); });

function listing(rows, options) {
  const temp = mkdtempDisposableSync(join(tmpdir(), "dure-namesakes-"));
  afterEachTemp.push(temp);
  const root = temp.path;
  const remote = installRemoteBackendFixture(root, rows, options);
  const environment = { PATH: `${remote.bin}:${process.env.PATH}`, DURE_SESSION_REQUEST_LOG: remote.requestLog,
    DURE_BACKEND_KNOWN_HOSTS_FILE: remote.knownHostsFile, DURE_BACKEND_SSH_REFERENCE_PROFILE: "remote-build",
    HOME: root, HMUX_DISCOVERY_ROOT: join(root, "discovery") };
  const cli = (...args) => runSessionCli(root, join(root, "unused"), args, environment);
  return { log: remote.requestLog, cli, ls: (...args) => cli("ls", ...args) };
}

describe("live agents with the same name", () => {
  it("counts only current bindings and keeps each backend separate, including aliases", () => {
    const row = (backendProfileId, id, name, state = "current") => ({
      backendProfileId, liveness: { state: "alive" }, clientProjection: { state, agents: [{ id, name }] },
      runtime: { agentRuntimeState: { lifecycle: "running", activity: "waiting", attention: "error",
        ...(id === "b" ? {} : { turnFailure: "provider_error" }) } },
    });
    const backends = ["one", "two", "alias"].map((backendProfileId) => ({
      backendProfileId, inventoryComplete: true, observationComplete: true, aliveComplete: true,
      ...(backendProfileId === "alias" ? { sameBackendAs: "one" } : {}),
    }));
    const sessions = [row("one", "a", "Scout"), row("alias", "b", "Scout"), row("one", "c", "Build"),
      row("one", "d", "Build"), row("two", "e", "Scout"), row("two", "f", "Build"), row("two", "g", "Build", "stale")];
    expect(liveAgentNames({ backends, sessions }).filter((group) => group.count > 1)).toMatchObject([
      { backendProfileId: "one", name: "Scout", failedTurnCount: 2, agentIds: ["a", "b"] },
      { backendProfileId: "one", name: "Build", failedTurnCount: 2, agentIds: ["c", "d"] },
    ]);
  });

  it("ends the table with each repeated name and exact IDs, using only the listing", () => {
    const { ls, log } = listing([chat(1, "Scout", failed), chat(2, "scout"), chat(3, "Build"), chat(4, "Build"),
      chat(5, "Scout", { agentId: "agent-2" }), chat(6, "Other"),
      { ...chat(7, "Other"), lifecycle: "exited", health: "exited" }]);
    const result = ls("--all-backends");
    expect(result.status, result.stderr).toBe(0);
    expect(result.stdout.trim().split("\n").slice(-2)).toEqual([
      'Backend remote-build has 2 live agents named "Scout". 1 failed to start the last turn. To remove them: dure remove agent-1 agent-2 --backend remote-build --yes',
      'Backend remote-build has 2 live agents named "Build". 0 failed to start the last turn. To remove them: dure remove agent-3 agent-4 --backend remote-build --yes',
    ]);
    expect(readFileSync(log, "utf8").trim().split("\n").map((line) => JSON.parse(line).operation).sort())
      .toEqual(["backend.release", "sessions.list"]);
    const report = JSON.parse(ls("--backend", "remote-build", "--json").stdout);
    expect(report.duplicateAgentNames).toEqual([
      { backendProfileId: "remote-build", name: "Scout", count: 2, failedTurnCount: 1, agentIds: ["agent-1", "agent-2"], atLeast: false },
      { backendProfileId: "remote-build", name: "Build", count: 2, failedTurnCount: 0, agentIds: ["agent-3", "agent-4"], atLeast: false },
    ]);
  });

  it("labels incomplete counts and respects provider filtering", () => {
    const sessions = [chat(1, "Scout"), { ...chat(2, "Scout"), provider_id: "claude" }];
    const { ls } = listing([], { results: { "sessions.list": { schemaVersion: 1, complete: true, sessions,
      truncation: { items: true, omittedCount: 1 } } } });
    expect(ls("--backend", "remote-build").stdout).toContain("at least 2 live agents");
    expect(JSON.parse(ls("--all-backends", "--hide-provider", "claude", "--json").stdout).duplicateAgentNames).toEqual([]);
  });

  it("reports the deadline range once before any backend request", () => {
    const { ls, log, cli } = listing([]);
    for (const deadline of ["0", "10001", "20000"]) {
      const result = ls("--all-backends", "--deadline-ms", deadline, "--json");
      expect(result.status).toBe(2);
      const report = JSON.parse(result.stdout);
      expect(report.error?.message).toContain("--deadline-ms must be an integer from 1 to 10000");
      expect(report).not.toHaveProperty("backends");
    }
    const inspect = cli("inspect", "abcdef12", "--backend", "remote-build", "--deadline-ms", "10001");
    expect(inspect.stdout).toContain("--deadline-ms must be an integer from 1 to 10000");
    expect(existsSync(log)).toBe(false);
    expect(ls("--all-backends", "--deadline-ms", "10000").status).toBe(0);
    expect(ls("--help").stdout).toContain("1 to 10000");
  });
});

async function launch(read, named = true) {
  const profile = { id: "build", transport: { kind: "ssh" }, expected: { capabilities: ["sessions.list"] } };
  let preview;
  const requestBackend = async (_profile, envelope, options) => {
    if (envelope.operation === "sessions.list") return read(options);
    if (envelope.operation === "agent_spawn.preview") preview = canonicalNativeReceipt(envelope.body);
    const receipt = envelope.operation === "agent_spawn.preview" ? preview : { ...succeededNativeReceipt(), plan: preview.plan };
    return { backend: { id: "fixture", generation: "fixture-1", protocol: { major: 1, minor: 0 },
      capabilities: ["agent_spawn.preview.v2", "agent_spawn.apply"], observedAtMs: Date.now() },
      result: { schemaVersion: 1, receipt } };
  };
  const { report } = await collectAgentRun({ ...request(), prompt: "never serialize this prompt", requestBackend,
    backend: { profile }, explicitName: named ? "codex-1" : undefined });
  expect(report.receipt?.state).toBe("succeeded");
  return report;
}

describe("a named launch", () => {
  it("includes other live agents already seen, excluding the new agent", async () => {
    const self = succeededNativeReceipt().plan.agentId;
    const read = vi.fn(async () => ({ result: { schemaVersion: 1, complete: true,
      sessions: [chat(1, "codex-1", failed), chat(2, "codex-1", { agentId: self })],
      truncation: { items: true, omittedCount: 2 } } }));
    const report = await launch(read);
    expect(read).toHaveBeenCalledOnce();
    expect(report.namesakes).toMatchObject({ backendProfileId: "build", count: 1, failedTurnCount: 1,
      agentIds: ["agent-1"], atLeast: true });
    expect(formatAgentRun(report)).toContain('Backend build already has at least 1 live agent named "codex-1"');
  });

  it("never waits for a slow read and skips it without an explicit name", async () => {
    const read = vi.fn(() => new Promise(() => {}));
    expect(await launch(read, false)).not.toHaveProperty("namesakes");
    expect(read).not.toHaveBeenCalled();
    expect(await launch(read)).not.toHaveProperty("namesakes");
    expect(read).toHaveBeenCalledOnce();
    expect(read.mock.calls[0][0].signal.aborted).toBe(true);
  });

  it("omits the note on failure or with no match", async () => {
    expect(await launch(async () => { throw new Error("timeout"); })).not.toHaveProperty("namesakes");
    expect(await launch(async () => ({ result: { schemaVersion: 1, complete: true,
      sessions: [chat(1, "other")] } }))).not.toHaveProperty("namesakes");
  });
});
