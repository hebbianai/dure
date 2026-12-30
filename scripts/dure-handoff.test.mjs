import { planHandOff } from "../cli/lib/run-hand-off.mjs";
import { execFileSync } from "node:child_process";
import { mkdtempDisposableSync, realpathSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, expect, it, vi } from "vitest";
import { parseLaunchArgs } from "../cli/lib/cli-options.mjs";
import { issueOwners, missingTargetHint } from "../cli/lib/handoff.mjs";
import { prepareIssue } from "../cli/lib/run-issue.mjs";
import { succeededNativeReceipt, succeededStructuredReceipt, trustGatedNativeReceipt } from "./fixtures/agent-spawn-receipts.mjs";

const backend = { profile: { id: "local", transport: { kind: "local" } } };
const state = { lifecycle: "running", activity: "waiting", attention: "none" };
function row(id, extra = {}) {
  return {
    sessionId: "session-" + id, workspaceId: "workspace-" + id,
    clientProjection: { state: "current", agents: [{ id: "agent-" + id, name: id }] },
    liveness: { state: "alive" }, runtime: { agentRuntimeState: state }, ...extra,
  };
}
function scope(sessions, complete = true) {
  return { environment: {}, backend, collect: async () => ({ kind: "dure.sessions.list", sessions, complete }) };
}
const held = (holder, more) => ({ claim: { holder, issue: "91", ...more } });

describe("a missing send target", () => {
  it("shows up to five real idle agents on the selected backend by exact ID", async () => {
    const advice = await missingTargetHint({ ...scope(["a", "b", "c", "d", "e", "f"].map((id) => row(id))),
      backend: { profile: { id: "office", transport: { kind: "ssh" } } }, backendSpecified: true });
    expect(advice.match(/dure send --backend office agent-[a-e] --file brief.md/g)).toHaveLength(5);
    expect(advice).not.toContain("agent-f");
  });

  it("leaves the caller, held inputs, background work and unavailable sessions out", async () => {
    const busy = (id, changes) => row(id, { runtime: { agentRuntimeState: { ...state, ...changes } } });
    const advice = await missingTargetHint({ ...scope([
      row("self"), row("gone", { liveness: { state: "exited" } }),
      row("unknown", { liveness: { state: "unknown" } }), busy("busy", { activity: "working" }),
      busy("background", { backgroundWork: true }), busy("gate", { attention: "approval_required" }),
      row("held", { heldPrompts: { count: 1 } }), row("first"),
    ]), environment: { DURE_AGENT_ID: "agent-self" } });
    expect(advice.trim().split("\n").slice(1)).toEqual(["  first  dure send agent-first --file brief.md"]);
  });

  it("offers a Run only after a complete empty lookup", async () => {
    expect(await missingTargetHint(scope([]))).toContain("dure run --prompt-file brief.md");
    expect(await missingTargetHint({ ...scope([]), source: "part 2.md" })).toContain("dure run --prompt-file 'part 2.md'");
    expect(await missingTargetHint(scope([row("lost", { liveness: { state: "unknown" } })]))).toBe("");
    expect(await missingTargetHint(scope([], false))).toBe("");
    expect(await missingTargetHint({ collect: async () => { throw Error("slow host"); } })).toBe("");
  });
});

describe("dure run --issue", () => {
  it("accepts an explicit issue and never reads numbers from a brief", () => {
    expect(parseLaunchArgs("run", ["--issue", "91", "Check #92"]).opts.issue).toBe("91");
    expect(parseLaunchArgs("run", ["Check #92"]).opts.issue).toBeUndefined();
    expect(parseLaunchArgs("run", ["--", "--issue", "92"]).opts.issue).toBeUndefined();
    for (const args of [["--issue"], ["--issue", "0"], ["--issue", "x"], ["--issue", "1", "--issue", "2"]]) {
      expect(parseLaunchArgs("run", args).error).toMatch(/issue/i);
    }
    expect(parseLaunchArgs("spawn", ["--issue", "91", "Work"]).error).toMatch(/issue/);
  });

  it("matches the bound session, drops stale and ambiguous claims and reports idle only from the live row", async () => {
    const same = row("dup").clientProjection;
    const list = scope([row("kept"), row("one", { clientProjection: same }),
      row("two", { clientProjection: { state: "current", agents: [{ id: "other", name: "dup" }] } }),
      row("closed", { liveness: { state: "exited" } }), row("new")]);
    expect(await issueOwners(list, [
      held("dup"), held("closed"), held("gone"), held("new", { sessionId: "old" }),
      held("new", { sessionId: "session-new", workspaceId: "another" }),
      held("new", { issue: "92" }), held("session-kept", { sessionId: "session-kept" }), held("agent-kept"),
    ], "91")).toEqual([{ agentId: "agent-kept", name: "kept", idle: true }]);
  });

  it("uses a proven agent across moves and otherwise keeps the session lookup", async () => {
    const list = scope([row("chat"), row("other")]);
    const reported = held("other", { sessionId: "session-other", workspaceId: "workspace-other" });
    expect(await issueOwners(list, [{ ...reported, agentId: "agent-chat" }], "91"))
      .toEqual([{ agentId: "agent-chat", name: "chat", idle: true }]);
    expect(await issueOwners(list, [{ ...reported, agentId: "agent-gone" }], "91")).toEqual([]);
    for (const record of [reported, { ...reported, agentId: null }]) {
      expect(await issueOwners(list, [record], "91"))
        .toEqual([{ agentId: "agent-other", name: "other", idle: true }]);
    }
  });

  it("names the agent a claim was made for, not the one that recorded it", async () => {
    const list = scope([row("lead"), row("worker")]);
    const owner = async (holder) =>
      (await issueOwners(list, [{ ...held(holder), agentId: "agent-lead" }], "91")).map(({ agentId }) => agentId);
    expect(await owner("worker")).toEqual(["agent-worker"]);
    expect(await owner("agent-worker")).toEqual(["agent-worker"]);
    expect(await owner("91")).toEqual(["agent-lead"]);
  });

  it("omits the caller by agent or session identity, keeping the other owner", async () => {
    const list = scope([row("lead"), row("other")]);
    for (const environment of [{ DURE_AGENT_ID: "agent-lead" }, { HMUX_SESSION_ID: "session-lead" }]) {
      expect(await issueOwners({ ...list, environment }, [held("lead"), held("other")], "91"))
        .toEqual([{ agentId: "agent-other", name: "other", idle: true }]);
    }
  });

  it("leaves a Chat worker's claim to the worker's own session", async () => {
    using repository = mkdtempDisposableSync(join(tmpdir(), "handoff-chat-"));
    execFileSync("git", ["init", "-q", repository.path]);
    const requestBackend = vi.fn(async () => ({ result: { claims: [], complete: true } }));
    const finish = await prepareIssue({ backend, requestBackend, issue: "91", root: repository.path, warn: vi.fn() });
    expect(await finish({ receipt: succeededStructuredReceipt() }, true)).toEqual({ number: "91", owners: [] });
    expect(requestBackend).toHaveBeenCalledTimes(1);
  });

  it("starts a worker for the lead's issue without warning or overwriting another worker issue", async () => {
    using directory = mkdtempDisposableSync(join(tmpdir(), "handoff-lead-"));
    execFileSync("git", ["init", "-q", directory.path]);
    const repository = realpathSync(join(directory.path, ".git"));
    const report = { receipt: succeededNativeReceipt() };
    const worker = report.receipt.plan.launch.sessionId;
    const claims = ["90", "91"].map((issue) => ({ ...held("agent-lead", { repository, issue }), agentId: "agent-lead" }));
    const warn = vi.fn();
    const requestBackend = vi.fn(async (_backend, request) => ({ result: request.operation === "work_claim.list"
      ? { claims, complete: true } : { recorded: true } }));
    const finish = await prepareIssue({ ...scope([row("lead")]), environment: { DURE_AGENT_ID: "agent-lead" },
      backend: { profile: { ...backend.profile, expected: { capabilities: ["work_claim.v1", "work_claim.per_issue.v1"] } } },
      requestBackend, issue: "91", root: directory.path, warn });
    claims.push(held(worker, { issue: "92", repository }));
    expect(await finish(report, true)).toEqual({ number: "91", owners: [], recorded: true });
    expect(warn).not.toHaveBeenCalled();
    expect(requestBackend.mock.calls.at(-1)[1]).toMatchObject({
      operation: "work_claim.put", body: { keepOtherIssues: true, claim: { holder: worker, issue: "91" } },
    });
    claims.push(held(worker, { issue: "91", repository, paths: ["src/"] }));
    expect(await finish(report, true)).toMatchObject({ recorded: true });
    expect(requestBackend).toHaveBeenCalledTimes(4);
  });

  it("claims a fresh session even when its first prompt is unconfirmed", async () => {
    using repository = mkdtempDisposableSync(join(tmpdir(), "handoff-uncertain-"));
    execFileSync("git", ["init", "-q", repository.path]);
    const requestBackend = vi.fn(async (_backend, request) => ({ result: request.operation === "work_claim.list"
      ? { claims: [], complete: true } : { recorded: true } }));
    const finish = await prepareIssue({ backend, requestBackend, issue: "91", root: repository.path, warn: vi.fn() });
    const receipt = trustGatedNativeReceipt();
    await finish({ receipt }, false);
    await finish({ receipt: { ...succeededStructuredReceipt(), state: receipt.state } }, true);
    expect(requestBackend).toHaveBeenCalledTimes(1);
    expect(await finish({ receipt }, true)).toEqual({ number: "91", owners: [], recorded: true });
    expect(requestBackend.mock.calls[2][1]).toMatchObject({
      operation: "work_claim.put", body: { claim: { issue: "91", sessionId: receipt.plan.launch.sessionId } },
    });
  });

  it("records a successful new start only, never a replay or a failed start", async () => {
    using repository = mkdtempDisposableSync(join(tmpdir(), "handoff-test-"));
    execFileSync("git", ["init", "-q", repository.path]);
    const requestBackend = vi.fn(async (_backend, request) => ({ result: request.operation === "work_claim.list"
      ? { claims: [], complete: true } : { recorded: true } }));
    const finish = await prepareIssue({ backend, requestBackend, issue: "91", root: repository.path, warn: vi.fn() });
    const report = { receipt: succeededNativeReceipt() };
    await finish(report, false);
    await finish({ receipt: { state: "failed" } }, true);
    expect(requestBackend).toHaveBeenCalledTimes(1);
    expect(await finish(report, true)).toEqual({ number: "91", owners: [], recorded: true });
    expect(requestBackend.mock.calls[2][1]).toMatchObject({
      operation: "work_claim.put", body: { claim: {
        issue: "91", holder: report.receipt.plan.launch.sessionId,
        repository: realpathSync(join(repository.path, ".git")),
      } },
    });
    requestBackend.mockResolvedValueOnce({ result: {
      claims: [held(report.receipt.plan.launch.sessionId, { issue: "92", paths: ["src/"] })], complete: true,
    } });
    expect(await finish(report, true)).toMatchObject({ recorded: false });
    expect(requestBackend).toHaveBeenCalledTimes(4);
  });

  it("never reads another computer's checkout, and leaves unavailable claim storage advisory", async () => {
    const requestBackend = vi.fn().mockRejectedValue(new Error("unsupported"));
    const options = { root: process.cwd(), requestBackend, issue: "91", warn: vi.fn() };
    expect(await prepareIssue({ ...options, backend: { profile: { transport: { kind: "ssh" } } } })).toBeNull();
    expect(requestBackend).not.toHaveBeenCalled();
    expect(await prepareIssue({ ...options, backend })).toBeNull();
  });
});

describe("dure run --hand-off", () => {
  const operation = "agent_runtime.hand_off.v1";
  const local = { profile: { ...backend.profile, expected: { capabilities: [operation] } } };
  const input = { opts: {}, backend: local, caller: { agentId: "parent" }, brief: "Review the tests\nDetails", retryKey: "key1" };

  it("routes the requested issue to its one other owner even when the caller holds it too", async () => {
    using directory = mkdtempDisposableSync(join(tmpdir(), "handoff-owners-"));
    execFileSync("git", ["init", "-q", directory.path]);
    const repository = realpathSync(join(directory.path, ".git"));
    const claims = [held("third", { repository, issue: "92" }), held("agent-lead", { repository }),
      held("worker", { repository }), held("agent-worker", { repository })];
    const requestBackend = vi.fn().mockResolvedValueOnce({ result: { claims, complete: true } })
      .mockResolvedValueOnce({ result: { state: "handed", agentId: "agent-worker", name: "worker" } });
    await planHandOff({ ...scope([row("lead"), row("worker"), row("third")]), ...input, requestBackend,
      caller: { agentId: "agent-lead" }, opts: { issue: "91" }, projectPath: directory.path });
    expect(requestBackend.mock.calls[1][1].body).toMatchObject({ reuse: "agent-worker" });
  });

  it("names the reason a backend can't be used", async () => {
    const error = Object.assign(new Error("the Hmux discovery root must be an existing absolute directory"),
      { code: "local_backend_hmux_discovery_root_invalid" });
    await expect(planHandOff({ ...input, backend: { error }, caller: undefined, requestBackend })).rejects.toBe(error);
  });

  it("keeps workers on a hand-off that starts now", () => {
    expect(parseLaunchArgs("run", ["--now", "--hand-off", "Review", "--with", "W"]).opts)
      .toMatchObject({ now: true, handOff: true, workers: ["W"], rest: ["Review"] });
  });

  it("moves up to 32 named workers only with a handoff and checks support before starting", async () => {
    const workers = Array.from({ length: 32 }, (_, i) => "agent-" + i);
    expect(parseLaunchArgs("run", ["--hand-off", "task", "--with", ...workers]).opts)
      .toMatchObject({ workers, rest: ["task"] });
    for (const args of [["--with", "one"], ["--hand-off", "task", "--with"],
      ["--hand-off", "task", "--with", ...workers, "extra"]]) expect(parseLaunchArgs("run", args).error).toBeTruthy();
    const requestBackend = vi.fn();
    await expect(planHandOff({ ...input, opts: { workers }, requestBackend })).rejects.toThrow(/Update/);
    expect(requestBackend).not.toHaveBeenCalled();
  });

  it("uses only the caller as parent, without a permission override, and accepts explicit reporters", () => {
    expect(parseLaunchArgs("run", ["--hand-off", "--reporter", "A", "--reporter", "B", "work"]).opts)
      .toMatchObject({ handOff: true, reporters: ["A", "B"], rest: ["work"] });
    for (const flag of ["--no-parent", "--skip-permissions", "--lead", "--cloud"]) {
      expect(parseLaunchArgs("run", ["--hand-off", flag, "work"]).error).toBeTruthy();
    }
    expect(parseLaunchArgs("run", ["--reporter", "A", "work"]).error).toBeTruthy();
    expect(parseLaunchArgs("spawn", ["--hand-off", "work"]).error).toBeTruthy();
    expect(parseLaunchArgs("run", ["--", "--hand-off"]).opts.handOff).toBeUndefined();
  });

  it("does nothing on an old backend, outside an agent or across backends", async () => {
    const requestBackend = vi.fn();
    for (const changes of [{ backend }, { caller: undefined }, { backend: { profile: { transport: { kind: "ssh" } } } }]) {
      await expect(planHandOff({ ...input, requestBackend, ...changes })).rejects.toThrow();
    }
    expect(requestBackend).not.toHaveBeenCalled();
  });

  it("keeps moved workers and names only the failed moves to repeat", async () => {
    const capability = "agent_manager.notices.v1";
    const current = { profile: { ...local.profile, expected: { capabilities: [operation, capability] } } };
    const page = (name) => ({ result: { schemaVersion: 1, nextCursor: null, runs: [{
      name, agentId: "agent-" + name, operationId: "run-" + name, providerId: "codex", workspaceId: "w",
      projectId: "p", launchState: "succeeded", createdAtMs: 1, updatedAtMs: 1,
    }] } });
    const requestBackend = vi.fn().mockResolvedValueOnce(page("one")).mockResolvedValueOnce(page("two"))
      .mockResolvedValueOnce({ result: { state: "start", key: "split-one" } })
      .mockResolvedValueOnce({ result: { state: "handed", agentId: "child", name: "Sam",
        workers: 1, failedWorkers: ["agent-two"], leadsNotTold: ["agent-one"] } });
    const plan = await planHandOff({ ...input, backend: current, registry: { state: "available", agents: [] },
      opts: { workers: ["one", "two"] }, requestBackend });
    expect(plan.workers).toEqual(["agent-one", "agent-two"]);
    const answer = await plan.finish();
    expect(requestBackend.mock.calls[3][1]).toMatchObject({ operation, requiredCapabilities: [operation, capability],
      body: { finish: "split-one", workers: ["agent-one", "agent-two"] } });
    expect(answer.ok).toBe(false);
    expect(answer.message).toContain("with 1 worker.");
    expect(answer.message).toContain("agent-one: --notify none");
    expect(answer.message).toContain("dure runs parent agent-two --parent child");
    expect(answer.message).not.toContain("dure runs parent agent-one");
  });

  it("uses one reserved key for the normal Run and its confirmation", async () => {
    const requestBackend = vi.fn().mockResolvedValueOnce({ result: { state: "start", key: "split-one" } })
      .mockResolvedValueOnce({ result: { state: "handed", agentId: "child", name: "Reviewer", pending: "another" } });
    const plan = await planHandOff({ ...input, requestBackend });
    expect(plan.key).toBe("split-one");
    expect(plan).not.toHaveProperty("workers");
    expect(requestBackend).toHaveBeenCalledTimes(1);
    const answer = await plan.finish();
    expect(answer.message).toContain("unconfirmed for another");
    expect(requestBackend.mock.calls[1][1]).toMatchObject({ operation, requiredCapabilities: [operation],
      body: { finish: "split-one", brief: input.brief, caller: input.caller } });
  });

  it.each(["uncertain", "pending", "unrelated", "claimed", "already", "handed"])(
    "never falls back to a new worker after a %s response", async (state) => {
      const requestBackend = vi.fn(async () => ({ result: { state, agentId: "child", name: "Reviewer" } }));
      const result = await planHandOff({ ...input, requestBackend, chooseOwner: async () => ({ reuse: "child" }) });
      expect(result.key).toBeUndefined();
      expect(result.ok).toBe(state === "handed");
      if (state === "already") expect(result.message).toContain("dure send child");
      expect(requestBackend).toHaveBeenCalledTimes(1);
    });
});
