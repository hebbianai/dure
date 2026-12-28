import { describe, expect, it, vi } from "vitest";
import { collectSchedulePrune, formatSchedulePrune, schedulePruneExitCode } from "../cli/lib/schedule-prune.mjs";

const RUNTIME_CAPABILITY = "schedule.runtime_observation_v1";
const backend = (capabilities = [RUNTIME_CAPABILITY]) => ({
  profile: { id: "devbox", transport: { kind: "local" }, expected: { capabilities } },
});
const session = { sessionId: "session-1", workspaceId: "workspace-1", providerId: "codex", runnerPrincipal: "local-user",
  runnerInstance: "runner-1", channelEpoch: "1", hostInstanceId: "host-1", terminalEpoch: "terminal-1" };
const native = (fields) => ({ state: "observed", observedAtMs: 2, session, lifecycle: "running", activity: "waiting",
  attention: "none", ...fields });
const unavailable = (errorCode, fields = {}) => ({ state: "unavailable", observedAtMs: 2, errorCode, ...fields });

function occurrence(key, runtime, fields = {}) {
  return { schemaVersion: 2, scheduleId: "nightly", scheduleRevision: 1,
    trigger: { kind: "scheduled", scheduledForMs: 1_700_000_040_000 }, idempotencyKey: key, launchState: "started",
    operationId: `spawn-${key}`, ...(runtime ? { runtime } : {}), createdAtMs: 1, updatedAtMs: 1, ...fields };
}

// Every runtime status a scheduled Run can report, with whether prune stops it.
const OCCURRENCES = [
  occurrence("prompt", native({ lifecycle: "starting" })),
  occurrence("input", native({ attention: "input_required" })),
  occurrence("approval", native({ attention: "approval_required" })),
  occurrence("signed-out", native({ attention: "input_required", signedOut: true })),
  occurrence("limit", native({ attention: "error" })),
  occurrence("waiting", native({})),
  occurrence("exited", native({ lifecycle: "exited" })),
  occurrence("chat-idle", unavailable("schedule_runtime_not_native", { conversation: { activity: "waiting", attention: "none" } })),
  occurrence("chat-failed", unavailable("schedule_runtime_not_native", { conversation: { activity: "waiting", attention: "error" } })),
  occurrence("working", native({ activity: "working" })),
  occurrence("chat-working", unavailable("schedule_runtime_not_native", { conversation: { activity: "working", attention: "none" } })),
  occurrence("asleep", unavailable("schedule_runtime_sleeping")),
  occurrence("stopped", unavailable("schedule_runtime_stopped")),
  occurrence("timed-out", unavailable("schedule_runtime_observation_timeout")),
  occurrence("reported", undefined, { run: { runId: "run-1", taskId: "task-1", dispatchId: "dispatch-1", generation: 1,
    workspaceId: "workspace-1", completed: true } }),
  occurrence("queued", undefined, { launchState: "pending", operationId: undefined }),
  occurrence("folder-waits", unavailable("agent_spawn_waiting_for_folder_trust"), { launchState: "pending" }),
  occurrence("failed", undefined, { launchState: "failed", errorCode: "hmux_managed_runtime_failed" }),
  // A prompt sent to an agent that exists started no Run: that agent is not the schedule's to remove,
  // however it stands.
  occurrence("sent-prompt", native({}), { agentId: "agent-kept", operationId: "schedule-prompt-1" }),
].map((item) => JSON.parse(JSON.stringify(item)));

const IDLE_KEYS = ["prompt", "input", "approval", "signed-out", "limit", "waiting", "exited", "chat-idle", "chat-failed"];

function fixture({ occurrences = OCCURRENCES, runs = (operationId) => [{ agentId: `agent-${operationId.slice(6)}`,
  operationId, name: "nightly-review", providerId: "codex", workspaceId: "workspace-1", projectId: "dure",
  launchState: "succeeded", createdAtMs: 1, updatedAtMs: 1 }] } = {}) {
  const requestBackend = vi.fn(async (_profile, request) => {
    if (request.operation === "schedule.occurrences") {
      return { backend: { id: "devbox" }, result: { schemaVersion: 1, occurrences } };
    }
    if (request.operation === "agent_spawn.list") {
      return { result: { schemaVersion: 1, nextCursor: null, runs: runs(request.body.selector) } };
    }
    throw new Error(`Unexpected operation: ${request.operation}`);
  });
  const removeAgent = vi.fn(async (agentId) => ({ apiVersion: "dure.agent-stop/v1", ok: agentId !== "agent-limit",
    agent: { id: agentId, name: "nightly-review" },
    ...(agentId === "agent-limit"
      ? { error: { code: "agent_dispatch_stop_failed", message: "Inspect it with dure runs show" } }
      : { dispatchStop: { status: "workspace_preserved", workspaceDisposition: "preserve" } }) }));
  const prune = (options = {}) => collectSchedulePrune({ scheduleId: "nightly", backend: backend(), requestBackend,
    removeAgent, ...options });
  return { requestBackend, removeAgent, prune,
    operations: () => requestBackend.mock.calls.map(([, request]) => [request.operation, request.body]) };
}

describe("dure schedule prune", () => {
  it("lists the Runs that hold a runtime but run no turn and stops nothing without --yes", async () => {
    const f = fixture();
    const report = await f.prune();
    expect(report).toMatchObject({ kind: "dure.schedules.prune", action: "prune", scheduleId: "nightly",
      applied: false, complete: true });
    // A stopped Run has nothing left to stop, so it is not counted at all.
    expect(report.skipped).toEqual({ providerWorking: 2, asleep: 1, runtimeUnavailable: 1 });
    expect(report.runs.map((run) => run.idempotencyKey)).toEqual(IDLE_KEYS);
    expect(report.runs[1]).toEqual({ idempotencyKey: "input", operationId: "spawn-input",
      runtimeStatus: "inputRequired", status: "Waiting for input; awaiting report" });
    expect(report.runs.every((run) => run.stop === undefined)).toBe(true);
    expect(f.removeAgent).not.toHaveBeenCalled();
    expect(f.operations()).toEqual([["schedule.occurrences",
      { schemaVersion: 1, scheduleId: "nightly", maxItems: 256, includeRuntime: true }]]);
    expect(schedulePruneExitCode(report)).toBe(0);

    const text = formatSchedulePrune(report);
    expect(text).toContain("Schedule nightly: 9 idle Runs would be stopped; workspaces are kept.");
    expect(text).toContain("input\tWaiting for input; awaiting report");
    expect(text).toContain("Left alone: 2 working, 1 asleep after idle, 1 with no runtime status; run again to include it.");
    expect(text).toContain("Stop them: dure schedule prune nightly --backend devbox --yes");
  });

  it("does not promise a retry for a permanently unavailable runtime on an older backend", async () => {
    const f = fixture({ occurrences: [occurrence("gone", unavailable("schedule_runtime_unbound"))] });
    const report = await f.prune();
    expect(report.skipped).toEqual({ runtimeUnavailable: 1 });
    expect(formatSchedulePrune(report)).not.toMatch(/run again/);
    expect(formatSchedulePrune(report)).toContain("1 agent state unreadable");
  });

  it("keeps a timeout separate from an unreadable legacy runtime in the retry advice", async () => {
    const f = fixture({ occurrences: [
      occurrence("gone", unavailable("schedule_runtime_unbound")),
      occurrence("slow", unavailable("schedule_runtime_observation_timeout")),
    ] });
    const report = await f.prune();
    expect(report.skipped).toEqual({ runtimeUnavailable: 2 });
    expect(formatSchedulePrune(report)).toContain("1 agent state unreadable, 1 with no runtime status; run again to include it");
  });

  it("stops each idle Run by its Agent ID through the stop path and reports every result", async () => {
    const f = fixture();
    const report = await f.prune({ apply: true });
    expect(f.removeAgent.mock.calls.map(([agentId]) => agentId)).toEqual(IDLE_KEYS.map((key) => `agent-${key}`));
    expect(f.removeAgent.mock.calls[0][1]).toEqual(backend());
    // Each Agent ID comes from the Run record its occurrence's launch wrote.
    expect(f.operations().slice(1)).toEqual(IDLE_KEYS.map((key) =>
      ["agent_spawn.list", { schemaVersion: 1, selector: `spawn-${key}` }]));
    expect(report).toMatchObject({ applied: true });
    expect(report.runs[0].stop).toMatchObject({ ok: true, dispatchStop: { status: "workspace_preserved" } });
    expect(report.runs[4].stop).toMatchObject({ ok: false, error: { code: "agent_dispatch_stop_failed" } });
    // One failed stop fails the command, as dure remove does.
    expect(schedulePruneExitCode(report)).toBe(1);

    const text = formatSchedulePrune(report);
    expect(text).toContain("Schedule nightly: stopped 8 of 9 idle Runs; workspaces are kept.");
    expect(text).toContain("prompt\tnightly-review stopped and removed (workspace_preserved); workspace preserved");
    expect(text).toContain("limit\tagent_dispatch_stop_failed: Inspect it with dure runs show");
    expect(text).not.toContain("Stop them:");
  });

  it("reports a Run whose Run record is missing without stopping anything for it", async () => {
    const f = fixture({ occurrences: [OCCURRENCES[1]], runs: () => [] });
    const report = await f.prune({ apply: true });
    expect(f.removeAgent).not.toHaveBeenCalled();
    expect(report.runs[0].stop).toEqual({ apiVersion: "dure.agent-stop/v1", ok: false,
      error: { code: "run_not_found", message: "No Run record on backend devbox matches spawn-input." } });
    expect(schedulePruneExitCode(report)).toBe(1);
  });

  it("says when nothing is idle", async () => {
    const f = fixture({ occurrences: [OCCURRENCES[9], OCCURRENCES[12], OCCURRENCES[14]] });
    const report = await f.prune({ apply: true });
    expect(report.runs).toEqual([]);
    expect(f.removeAgent).not.toHaveBeenCalled();
    expect(formatSchedulePrune(report)).toBe("Schedule nightly: no idle Runs to stop.\nLeft alone: 1 working.");
    expect(schedulePruneExitCode(report)).toBe(0);
  });

  it("names the occurrence window when the backend returned a full page", async () => {
    const occurrences = Array.from({ length: 256 }, (_, index) => ({ ...OCCURRENCES[9], idempotencyKey: `run-${index}` }));
    const report = await fixture({ occurrences }).prune();
    expect(report.complete).toBe(false);
    expect(formatSchedulePrune(report)).toContain("Read the newest 256 occurrences only; older Runs are not included.");
  });

  it("refuses a backend that cannot observe Run runtimes before sending a request", async () => {
    const f = fixture();
    const report = await f.prune({ backend: backend([]) });
    expect(report).toMatchObject({ kind: "dure.schedules.error", action: "prune",
      error: { code: "schedule_prune_runtime_unavailable", profileId: "devbox" } });
    expect(f.requestBackend).not.toHaveBeenCalled();
    expect(schedulePruneExitCode(report)).toBe(2);
    expect(formatSchedulePrune(report)).toContain("Update the backend, or remove each Run with dure remove.");
  });

  it("keeps a backend selection error as the schedule client reports it", async () => {
    const f = fixture();
    const report = await f.prune({ backend: { error: { code: "backend_profile_not_found" } } });
    expect(report).toMatchObject({ kind: "dure.schedules.error", action: "prune" });
    expect(f.requestBackend).not.toHaveBeenCalled();
  });
});
