// What a command that started an agent says of a start that waits on a person.
import { describe, expect, it, vi } from "vitest";
import { formatAgentRun } from "../cli/lib/agent-run.mjs";
import { runReceiptSummary } from "../cli/lib/run-presentation.mjs";
import { startWait, startWaitLines, watchStart, withReceiptStartWait } from "../cli/lib/start-wait.mjs";
import { succeededNativeReceipt } from "./fixtures/agent-spawn-receipts.mjs";

const running = { lifecycle: "running", activity: "waiting", attention: "none", source: "process_lifecycle" };
const waiting = { ...running, attention: "input_required" };
const { completed, plan } = succeededNativeReceipt();
const session = completed.find(({ stage }) => stage === "runtime_launch").evidence.session;
const runtime = { schemaVersion: 1, state: "stable", receipt: { schemaVersion: 1, agentId: "agent-1", selectionRevision: 1,
  providerId: "claude", executionProfile: { kind: "provider_default" }, permissionMode: plan.request.permissionMode,
  authority: { interactionProfile: "native_cli", authority: { ...session, runtimeWorkspaceId: "workspace-1",
    binding: { agentId: "agent-1", sessionId: "session-1", runtimeKindId: "runtime.hmux" } } } },
  projectionContext: { schemaVersion: 1, identity: { kind: "registered" },
    agent: { agentId: "agent-1", providerId: "claude", workspaceId: "workspace-1" },
    workspace: { workspaceId: "workspace-1", projectId: "project-1", rootPath: "/repo" },
    project: { projectId: "project-1", rootPath: "/repo" } } };

/** Watches a start whose Host reads as each of `states` in turn, then as the last. */
async function watched(states, { providerId = "claude", within } = {}) {
  let time = 0;
  const collect = vi.fn(async () => {
    const state = states[Math.min(collect.mock.calls.length, states.length) - 1];
    return state === undefined ? { ok: false } : { session: { runtime: { agentRuntimeState: state } } };
  });
  const requestBackend = vi.fn(async () => ({ result: runtime }));
  const wait = await watchStart({ agentId: "agent-1", providerId, backend: { profile: { id: "local" } }, requestBackend,
    collect, within, now: () => time, pause: async (ms) => { time += ms; } });
  return { wait, looks: collect.mock.calls.length, time, collect };
}

describe("startWait", () => {
  it("names what the Host shows, and nothing for a start that is done or not seen yet", () => {
    expect(startWait({ ...waiting, startupGate: "login" })).toBe("login");
    expect(startWait({ ...waiting, startupGate: "code_mode", inputReason: "first_run_prompt" })).toBe("code_mode");
    expect(startWait({ ...waiting, inputReason: "start_held" })).toBe("terminal");
    expect(startWait({ ...running, attention: "approval_required" })).toBe("approval");
    expect(startWait({ ...running, source: "provider_event" })).toBeUndefined();
    expect(startWait({ ...running, source: "provider_event", programStatus: { state: "blocked" } })).toBeUndefined();
    expect(startWait({ ...running, programStatus: { state: "idle" } })).toBeNull();
    expect(startWait({ ...running, lifecycle: "exited" })).toBeNull();
    expect(startWait(running)).toBeUndefined();
    expect(startWait(null)).toBeUndefined();
  });
});

describe("watchStart", () => {
  it("returns as soon as the agent's program is at its prompt", async () => {
    const { wait, looks } = await watched([running, running, { ...running, programStatus: { state: "idle" } }]);
    expect(wait).toBeNull();
    expect(looks).toBe(3);
  });

  it("looks past a first report and an open dialog, which a question can follow", async () => {
    const reported = { ...running, source: "provider_event" };
    const asked = await watched([...Array(8).fill(reported), { ...waiting, startupGate: "code_mode" }]);
    expect(asked.wait).toMatchObject({ on: "code_mode" });
    expect(await watched([reported])).toMatchObject({ wait: null, time: 10_000 });
    const dialog = { ...reported, programStatus: { state: "blocked" } };
    expect((await watched([dialog, dialog, dialog, { ...dialog, attention: "input_required" }])).wait).toMatchObject({ on: "terminal" });
  });

  it("keeps to the time its command has left", async () => {
    expect(await watched([running], { within: 3_000 })).toMatchObject({ wait: null, time: 3_000 });
    expect(await watched([running], { within: -1 })).toMatchObject({ wait: null, time: 0 });
  });

  it("waits for a Host that raises a silent start, and names its Session", async () => {
    const { wait, time, collect } = await watched([...Array(30).fill(running), { ...waiting, inputReason: "start_held" }]);
    expect(wait).toEqual({ on: "terminal", agentId: "agent-1", sessionId: "session-1", workspaceId: "workspace-1" });
    expect(time).toBe(30_000);
    expect(collect).toHaveBeenLastCalledWith(expect.objectContaining({ action: "show", sessionId: "session-1", workspaceId: "workspace-1" }));
  });

  it("gives up on a Host that never says, one it can't read, and a provider that may stay silent", async () => {
    const silent = await watched([running]);
    expect(silent.wait).toBeNull();
    expect(silent.time).toBeLessThanOrEqual(45_000);
    expect(await watched([undefined])).toMatchObject({ wait: null, looks: 1 });
    expect(await watched([waiting], { providerId: "codex" })).toMatchObject({ wait: null, looks: 0 });
  });
});

describe("withReceiptStartWait", () => {
  const seen = { on: "login", agentId: "agent-1", sessionId: "session-1", workspaceId: "workspace-1" };
  const receipt = succeededNativeReceipt();
  const undelivered = receipt.completed.filter(({ stage }) => stage !== "prompt_delivery");
  const held = { ...receipt, state: "prompt_delivery_uncertain", completed: undelivered,
    recovery: { kind: "do_not_replay_prompt", error_code: "agent_spawn_prompt_held" } };

  it("watches a start without a brief and one whose brief is held for a reason not named yet", async () => {
    for (const each of [{ ...receipt, completed: undelivered }, held]) {
      const watchOne = vi.fn(async () => seen);
      const report = await withReceiptStartWait({ receipt: each }, { within: 5 }, watchOne);
      expect(watchOne).toHaveBeenCalledWith({ agentId: receipt.plan.agentId, providerId: receipt.plan.request.providerId, within: 5 });
      expect(report.startWait).toEqual(seen);
      expect(runReceiptSummary(report).startupGate).toBe("login");
    }
  });

  it("shows how to finish first setup on the selected backend without resending a held task", () => {
    const report = { kind: "dure.agent_spawn.apply", found: true, source: { profileId: "server" },
      receipt: { ...held, plan: { ...held.plan, request: { ...held.plan.request, providerId: "claude" } } } };
    for (const startWait of [{ ...seen, on: "terminal" }, undefined]) {
      const run = { ...report, startWait };
      const summary = runReceiptSummary(run);
      expect(summary.startupGate).toBeNull();
      const { sessionId, workspaceId } = startWait ?? session;
      for (const text of [formatAgentRun(run), summary.error.message]) {
        expect(text).toContain("may still ask");
        expect(text).toContain("theme");
        expect(text).toContain("security notes");
        expect(text).toContain(`dure attach ${sessionId} --workspace ${workspaceId} --backend server`);
        expect(text.match(/dure attach/g)).toHaveLength(1);
        expect(text).toContain("do not send the task again");
      }
    }
    const login = runReceiptSummary({ ...report, startWait: seen });
    expect(login.error.message).toContain("not signed in");
    expect(login.error.message).not.toContain("theme");
  });

  it("asks nothing of a delivered brief, a gate the receipt names or a start that failed", async () => {
    const watchOne = vi.fn(async () => seen);
    const delivered = { ...receipt, completed: [...undelivered, { stage: "prompt_delivery" }] };
    const named = { ...held, recovery: { ...held.recovery, error_code: "agent_spawn_prompt_behind_login" } };
    for (const each of [delivered, named, { ...held, state: "failed", recovery: { kind: "none" } }, undefined]) {
      const report = { receipt: each };
      expect(await withReceiptStartWait(report, {}, watchOne)).toBe(report);
    }
    expect(watchOne).not.toHaveBeenCalled();
  });
});

describe("startWaitLines", () => {
  it("says that the agent runs, what it waits on and how to show it to the person", () => {
    const agent = { agentId: "agent-1", sessionId: "session-1", workspaceId: "workspace-1" };
    expect(startWaitLines(null)).toEqual([]);
    expect(startWaitLines({ on: "login", ...agent }, "server")).toEqual([
      "It runs, but it is not working yet. The agent's account is not signed in, and only a person signs it in. Show it to " +
        "them with dure attach session-1 --workspace workspace-1 --backend server in a terminal, or dure runs open agent-1 " +
        "--space SPACE --backend server in the app.",
      "It reads nothing before that. dure send refuses until then.",
    ]);
    expect(startWaitLines({ on: "terminal", ...agent })[0]).toContain("Something in the agent's terminal needs a person.");
  });
});
