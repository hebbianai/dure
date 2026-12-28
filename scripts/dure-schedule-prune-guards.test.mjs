import { describe, expect, it, vi } from "vitest";
import { BackendTransportError } from "../cli/lib/backend-transport.mjs";
import { collectSchedulePrune, formatSchedulePrune, schedulePruneExitCode } from "../cli/lib/schedule-prune.mjs";

const capability = "schedule.cleanup_v1";
function protectedAgent(key, reason) {
  return { agentId: `agent-${key}`, name: `review-${key}`, reason };
}

function occurrence(key, fields = {}) {
  return { schemaVersion: 2, scheduleId: "nightly", scheduleRevision: 1, idempotencyKey: key,
    trigger: { kind: "scheduled", scheduledForMs: 60_000 }, createdAtMs: 60000, updatedAtMs: 60001,
    launchState: "started", operationId: `spawn-${key}`, blockedReason: "usage_limit",
    runtime: { state: "unavailable", errorCode: "schedule_runtime_not_native", observedAtMs: 2,
      conversation: { activity: "waiting", attention: "error" } },
    cleanup: { agentId: `agent-${key}`, name: `review-${key}`, revision: "a".repeat(64) }, ...fields };
}

const finished = { runId: "r", taskId: "t", dispatchId: "d", workspaceId: "w", generation: 1, completed: true };

async function fixture(occurrences, options = {}) {
  const operations = [];
  const capabilities = ["schedule.agent_target_v1", "schedule.runtime_observation_v1", "schedule.progress_v1",
    ...options.old ? [] : [capability]];
  const backend = { profile: { id: "remote", transport: { kind: "ssh" }, expected: { capabilities } } };
  const requestBackend = async (profile, request) => {
    operations.push(request.operation);
    expect(profile).toBe(backend.profile);
    if (options.unknown) throw new BackendTransportError("backend_transport_remote_error",
      { details: { code: "schedule_not_found", disposition: "terminal" } });
    expect(request.operation).toBe("schedule.occurrences");
    expect(request.requiredCapabilities.includes(capability)).toBe(!options.old);
    expect(request.body.scheduleId).toBe("nightly");
    return { result: { schemaVersion: 1, occurrences: JSON.parse(JSON.stringify(occurrences)) } };
  };
  const removeAgent = vi.fn(options.remove ?? (async () => ({ ok: true, dispatchStop: { status: "workspace_preserved" } })));
  const report = await collectSchedulePrune({ scheduleId: "nightly", backend, requestBackend, removeAgent, apply: options.apply });
  return { report, text: formatSchedulePrune(report), exit: schedulePruneExitCode(report), operations, removeAgent };
}

describe("guarded schedule prune", () => {
  it("has nothing to remove without any runs", async () => {
    const f = await fixture([], { apply: true });
    expect(f.text).toMatch(/no idle Runs to stop/i);
    expect(f.exit).toBe(0);
    expect(f.removeAgent).not.toHaveBeenCalled();
  });

  it.each([
    ["question", "provider waiting for an answer or approval"],
    ["sign_in", "sign-in required"],
    ["usage_limit", "provider usage limit reached"],
    ["no_turn", "no turn started within 10 minutes"],
  ])("previews %s in the words of schedule runs without even planning a stop", async (blockedReason, words) => {
    const f = await fixture([occurrence("one", { blockedReason })]);
    expect(f.operations).toEqual(["schedule.occurrences"]);
    expect(f.removeAgent).not.toHaveBeenCalled();
    expect(f.text).toContain("review-one");
    expect(f.text).toContain("1970-01-01T00:01:00.000Z");
    expect(f.text).toContain(words);
    expect(f.report.runs[0].blockedReason).toBe(blockedReason);
    expect(f.report).toMatchObject({ kind: "dure.schedules.prune", applied: false,
      runs: [{ agentId: "agent-one", name: "review-one", scheduledForMs: 60000, status: expect.stringContaining(words) }] });
  });

  it.each([
    ["working", { runtime: { state: "unavailable", errorCode: "schedule_runtime_not_native",
      observedAtMs: 2, conversation: { activity: "working", attention: "none" } } }, /working/i],
    ["manual", { trigger: { kind: "manual" }, cleanup: protectedAgent("one", "manual") }, /by hand/i],
    ["prompt", { agentId: "someone", blockedReason: undefined }, /existing agent/i],
    ["failed start", { launchState: "failed", operationId: undefined, errorCode: "start_failed", cleanup: undefined }, /failed to start/i],
    ["queued", { launchState: "pending", cleanup: undefined }, /pending/i],
    ["missing observation", { runtime: undefined }, /unreadable/i],
    ["unavailable host", { runtime: { state: "unavailable", errorCode: "unreachable", observedAtMs: 1 } }, /unreadable/i],
    ["missing proof", { cleanup: undefined }, /unreadable/i],
    ["later input", "input", /written to/i],
    ["open goal", "goal", /open goal/i],
    ["renamed", "renamed", /renamed/i],
    ["decision", "decision", /decision/i],
    ["manager", "manager", /manages/i],
    ["untracked work", "worktree", /untracked/i],
    ["unmerged commits", "worktree", /commits/i],
    ["incomplete history", "history", /input history/i],
    ["future status", "future", /unreadable/i],
  ])("leaves %s alone and explains it", async (_, value, reason) => {
    const fields = typeof value === "string" ? { cleanup: { agentId: "agent-one", name: "review-one", reason: value } } : value;
    const f = await fixture([JSON.parse(JSON.stringify(occurrence("one", fields)))], { apply: true });
    expect(f.removeAgent).not.toHaveBeenCalled();
    expect(f.report.runs).toEqual([]);
    expect(f.text).toMatch(reason);
    expect(f.report.leftAlone).toHaveLength(1);
  });

  it("includes a resting agent that reported and sends the exact ID and observed revision", async () => {
    const run = occurrence("report", { run: finished, runtime: {
      state: "unavailable", errorCode: "schedule_runtime_sleeping", observedAtMs: 2 } });
    const f = await fixture([run], { apply: true });
    expect(f.text).toMatch(/finished/i);
    expect(f.removeAgent).toHaveBeenCalledWith("agent-report", expect.objectContaining({ profile: expect.objectContaining({ id: "remote" }) }),
      { operationId: "spawn-report", revision: run.cleanup.revision });
    expect(f.exit).toBe(0);
  });

  it("reports each result in order even when the middle removal fails", async () => {
    const calls = [];
    const f = await fixture(["a", "b", "c"].map(key => occurrence(key)), { apply: true, remove: async id => {
      calls.push(id);
      await Promise.resolve();
      calls.push("done");
      return id === "agent-b" ? { ok: false, error: { code: "agent_dispatch_stop_conflict", message: "Agent changed" } }
        : { ok: true, dispatchStop: { status: "workspace_preserved" } };
    } });
    expect(calls).toEqual(["agent-a", "done", "agent-b", "done", "agent-c", "done"]);
    expect(f.exit).toBe(1);
    expect(f.report.runs.map(r => r.stop.ok)).toEqual([true, false, true]);
    expect(f.text).toMatch(/review-b.*Agent changed/);
    expect(f.text).toMatch(/review-c.*removed/);
  });

  it("still includes an idle Chat without a report or a recorded blockage", async () => {
    const item = occurrence("new");
    delete item.blockedReason;
    item.runtime.conversation.attention = "none";
    const f = await fixture([item], { apply: true });
    expect(f.removeAgent).toHaveBeenCalledTimes(1);
    expect(f.report.runs[0].runtimeStatus).toBe("chatIdle");
  });

  it("keeps going on a thrown transport error", async () => {
    const f = await fixture([occurrence("a"), occurrence("b")], { apply: true, remove: async id => {
      if (id === "agent-a") throw new BackendTransportError("backend_transport_unavailable");
      return { ok: true, dispatchStop: { status: "workspace_preserved" } };
    } });
    expect(f.exit).toBe(1);
    expect(f.report.runs.map(r => r.stop.ok)).toEqual([false, true]);
  });

  const terminal = { state: "observed", observedAtMs: 1, lifecycle: "running", activity: "waiting", attention: "none",
    session: { sessionId: "s", workspaceId: "w", providerId: "codex", runnerPrincipal: "user", runnerInstance: "i",
      channelEpoch: "1", hostInstanceId: "h", terminalEpoch: "t" } };

  it.each([
    ["providerStarting", { lifecycle: "starting" }], ["providerWaiting", {}],
    ["signedOut", { attention: "input_required", signedOut: true }], ["providerError", { attention: "error" }],
    ["inputRequired", { attention: "input_required" }], ["approvalRequired", { attention: "approval_required" }],
    ["exitedWithoutReport", { lifecycle: "exited" }],
  ])("keeps %s terminal runs in the preview with an input warning", async (runtimeStatus, fields) => {
    const run = occurrence("term", { runtime: { ...terminal, ...fields } });
    delete run.blockedReason;
    const f = await fixture([run]);
    expect(f.text.split("\n").find(line => line.includes("review-term"))).toMatch(/can't tell whether .*typed/i);
    expect(f.text.split("\n").at(-1)).toBe("Stop them: dure schedule prune nightly --backend remote --yes");
    expect(f.report.runs[0]).toMatchObject({ idempotencyKey: "term", operationId: "spawn-term", runtimeStatus,
      agentId: "agent-term", warning: expect.stringMatching(/typed/i) });
    expect(f.removeAgent).not.toHaveBeenCalled();
    const applied = await fixture([run], { apply: true });
    expect(applied.removeAgent).toHaveBeenCalledWith("agent-term", expect.anything(),
      { operationId: "spawn-term", revision: run.cleanup.revision });
  });

  it("keeps finished terminals, working agents and sleeping agents without a report", async () => {
    const f = await fixture([
      occurrence("done", { run: finished, runtime: terminal, cleanup: protectedAgent("done", "history") }),
      occurrence("working", { runtime: { ...terminal, activity: "working" } }),
      occurrence("sleep", { runtime: { state: "unavailable", observedAtMs: 1, errorCode: "schedule_runtime_sleeping" } }),
    ], { apply: true });
    expect(f.removeAgent).not.toHaveBeenCalled();
    expect(f.report.skipped).toEqual({ providerWorking: 1, asleep: 1 });
    expect(f.report.leftAlone.map(row => row.reason)).toEqual(["history", "working", "asleep"]);
    expect(f.text).toMatch(/input history.*review-done/i);
    expect(f.text).toMatch(/working.*review-working/i);
    expect(f.text).toMatch(/asleep.*review-sleep/i);
  });

  it("keeps status counts separate from the reasons behind the same status", async () => {
    const f = await fixture(["manager", "worktree"].map(reason => occurrence(reason,
      { cleanup: { agentId: "a-" + reason, name: "n-" + reason, reason } })));
    expect(f.report.skipped).toEqual({});
    expect(f.text.split("\n").filter(line => line.startsWith("Left alone:"))).toHaveLength(2);
    expect(f.text).toMatch(/manages.*n-manager/);
    expect(f.text).toMatch(/untracked.*n-worktree/);
  });

  it("groups agents left alone by reason", async () => {
    const f = await fixture(["a", "b"].map(key => occurrence(key, { trigger: { kind: "manual" }, cleanup: protectedAgent(key, "manual") })));
    expect(f.text.split("\n").filter(line => /by hand/.test(line))).toEqual([expect.stringMatching(/2 .*by hand.*review-a.*review-b/)]);
  });

  it("never lists or removes the target of a message schedule", async () => {
    const f = await fixture([occurrence("sent", { agentId: "kept", blockedReason: undefined, cleanup: undefined })], { apply: true });
    expect(f.removeAgent).not.toHaveBeenCalled();
    expect(f.report.messages).toBe(true);
    expect(f.operations).toEqual(["schedule.occurrences"]);
    expect(f.text).toMatch(/existing agent/i);
    expect(f.exit).toBe(0);
  });

  it("reports a schedule_not_found error from the occurrences request", async () => {
    const f = await fixture([], { unknown: true, apply: true });
    expect(f.exit).toBe(2);
    expect(f.text).toContain("schedule_not_found");
    expect(f.operations).toEqual(["schedule.occurrences"]);
  });

  it("uses retained launches after deletion and never asks for a live schedule", async () => {
    const f = await fixture([occurrence("retained")], { apply: true });
    expect(f.operations).toEqual(["schedule.occurrences"]);
    expect(f.removeAgent).toHaveBeenCalledOnce();
    expect(f.exit).toBe(0);
  });

  it("does not list names or keys of failed launches or removed agents", async () => {
    const f = await fixture([
      occurrence("old-failure", { launchState: "failed", errorCode: "failed", cleanup: undefined }),
      occurrence("gone", { cleanup: protectedAgent("gone", "removed"),
        runtime: { state: "unavailable", observedAtMs: 1, errorCode: "schedule_runtime_stopped" } }),
    ], { apply: true });
    expect(f.removeAgent).not.toHaveBeenCalled();
    expect(f.text).not.toMatch(/gone|old-failure/);
    expect(f.report.skipped).toEqual({});
  });

  it("reports a timeout as unreadable with a retry instruction", async () => {
    const f = await fixture([occurrence("slow", { cleanup: undefined,
      runtime: { state: "unavailable", observedAtMs: 1, errorCode: "schedule_runtime_observation_timeout" } })], { apply: true });
    expect(f.report.leftAlone[0]).toMatchObject({ reason: "unreadable", message: expect.stringMatching(/run again to include it/i) });
    expect(f.text).toMatch(/unreadable.*run again to include it.*slow/i);
    expect(f.removeAgent).not.toHaveBeenCalled();
  });

  it("prints results on Node versions without Map.groupBy", async () => {
    const original = Map.groupBy;
    try {
      Map.groupBy = undefined;
      const f = await fixture([occurrence("now"), occurrence("kept", { cleanup: protectedAgent("kept", "manager") })], { apply: true });
      expect(f.text).toMatch(/review-now.*removed/);
      expect(f.text).toMatch(/manages.*review-kept/);
    } finally {
      Map.groupBy = original;
    }
  });

  it("uses the original prune protocol on an older backend", async () => {
    const run = occurrence("old");
    delete run.cleanup;
    const f = await fixture([run], { old: true });
    expect(f.operations).toEqual(["schedule.occurrences"]);
    expect(f.exit).toBe(0);
    expect(f.report.runs[0].runtimeStatus).toBe("turnFailed");
    expect(f.text).not.toMatch(/update|upgrade/i);
    expect(f.removeAgent).not.toHaveBeenCalled();
  });
});
