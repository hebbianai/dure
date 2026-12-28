import { existsSync, mkdtempDisposableSync, utimesSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, expect, it, vi } from "vitest";
import {
  AGENT_SPAWN_CONVERSATION_OBSERVATION_CAPABILITY,
  AGENT_SPAWN_PARENT_AGENT_CAPABILITY,
  AGENT_SPAWN_PARENT_CLAIM_CAPABILITY,
  AGENT_SPAWN_PARENT_LINK_CAPABILITY,
  backendObservesRunConversations,
  collectAgentSpawnQuery,
  readRunConversation,
} from "../cli/lib/agent-spawn-query.mjs";
import { callerSession } from "../cli/lib/contracts/caller-session.mjs";
import { callerParent, resolveRunParent } from "../cli/lib/run-parent.mjs";
import {
  AGENT_SPAWN_CHILDREN_CAPABILITY,
  classifyChild,
  listChildRuns,
  readChildren,
} from "../cli/lib/run-children.mjs";
import { runReceiptSummary } from "../cli/lib/run-presentation.mjs";
import { collectWait, parseWaitArguments, runWaitCommand } from "../cli/lib/wait-command.mjs";
import { projectSession } from "../cli/lib/session-runtime-projection.mjs";
import { receipt, request } from "./fixtures/agent-spawn-receipts.mjs";
import { hmuxSession } from "./lib/dure-session-test-fixture.mjs";

const prompt = "never serialize this prompt";
const PARENT = { sessionId: "session-lead", workspaceId: "workspace-lead" };
const CALLER_ENV = { HMUX_SESSION_ID: PARENT.sessionId, HMUX_WORKSPACE_ID: PARENT.workspaceId };
const PARENT_AGENT = { agentId: "agent-coordinator" };
// A Chat agent's tool shell: its structured runtime names the Agent, and the
// runtime's own managed Session may also be in the environment.
const CHAT_CALLER_ENV = {
  DURE_AGENT_ID: PARENT_AGENT.agentId,
  HMUX_SESSION_ID: "codex-chat-runtime",
  HMUX_WORKSPACE_ID: "workspace-runtime",
};
const BOTH_LINKS = [AGENT_SPAWN_PARENT_LINK_CAPABILITY, AGENT_SPAWN_PARENT_AGENT_CAPABILITY];
const CLAIMS = [...BOTH_LINKS, AGENT_SPAWN_PARENT_CLAIM_CAPABILITY];

function backend({ kind = "local", capabilities = [AGENT_SPAWN_PARENT_LINK_CAPABILITY] } = {}) {
  return {
    profile: {
      id: kind === "local" ? "local" : "remote-a",
      transport: kind === "local"
        ? { kind: "local" }
        : { kind: "ssh", host: "dev.example.test", port: 2222, user: "dev" },
      expected: { capabilities: ["agent_spawn.preview.v2", "agent_spawn.list", ...capabilities] },
    },
    transportOptions: {},
  };
}

function registry(agents) {
  return { state: "available", agents };
}

describe("dure run records its parent", () => {
  it("records the calling agent's exact Session on the local backend", () => {
    expect(callerSession(CALLER_ENV)).toEqual(PARENT);
    expect(resolveRunParent({ environment: CALLER_ENV, backend: backend() }))
      .toEqual({ parent: { session: PARENT }, source: "caller_session" });
  });

  it("records nothing outside an agent, with --no-parent, or for another backend", () => {
    expect(resolveRunParent({ environment: {}, backend: backend() }))
      .toEqual({ parent: undefined, source: "none" });
    expect(resolveRunParent({ environment: CALLER_ENV, noParent: true, backend: backend() }))
      .toEqual({ parent: undefined, source: "none" });
    // This machine's Hmux Session is not a Session on an SSH backend.
    expect(resolveRunParent({ environment: CALLER_ENV, backend: backend({ kind: "ssh" }) }))
      .toEqual({ parent: undefined, source: "none" });
  });

  it("skips the automatic link on a backend that can't record it", () => {
    expect(resolveRunParent({ environment: CALLER_ENV, backend: backend({ capabilities: [] }) }))
      .toEqual({ parent: undefined, source: "unsupported" });
  });

  it("refuses an explicit parent the backend can't record", () => {
    expect(() => resolveRunParent({
      selector: "session-x", workspaceId: "workspace-x", backend: backend({ capabilities: [] }),
    })).toThrow(expect.objectContaining({ code: "run_parent_unsupported" }));
  });

  it("resolves --parent by exact Session, Agent name or Agent ID", () => {
    const agents = [{
      id: "agent-lead", name: "lead", sessionId: PARENT.sessionId,
      runtimeBinding: { source: "local", hostId: "local", ...PARENT },
    }];
    expect(resolveRunParent({ selector: "session-x", workspaceId: "workspace-x", environment: CALLER_ENV, backend: backend() }))
      .toEqual({ parent: { session: { sessionId: "session-x", workspaceId: "workspace-x" } }, source: "explicit" });
    // The app's list names the Agent and the Session it shows the Agent in.
    for (const selector of ["lead", "agent-lead", PARENT.sessionId]) {
      expect(resolveRunParent({ selector, registry: registry(agents), backend: backend() }))
        .toEqual({ parent: { agentId: "agent-lead", session: PARENT }, source: "explicit" });
    }
    expect(() => resolveRunParent({ selector: "missing", registry: registry(agents), backend: backend() }))
      .toThrow(expect.objectContaining({ code: "run_parent_not_found" }));
    expect(() => resolveRunParent({ selector: "lead", registry: registry(agents), backend: backend({ kind: "ssh" }) }))
      .toThrow(expect.objectContaining({ code: "run_parent_backend_mismatch" }));
    // On a server the list names the SSH Host and, beside it, the backend.
    const remote = [{ ...agents[0], runtimeBinding: { ...PARENT, source: "ssh", hostId: "host-Ab3xYz_1", backendProfileId: "remote-a" } }];
    expect(resolveRunParent({ selector: "lead", registry: registry(remote), backend: backend({ kind: "ssh" }) }).parent)
      .toEqual({ agentId: "agent-lead", session: PARENT });
    expect(() => resolveRunParent({ selector: "lead", registry: registry(remote), backend: backend() }))
      .toThrow(expect.objectContaining({ code: "run_parent_backend_mismatch" }));
  });

  it("sends the parent in the spawn preview and reads it back from the Run receipt", async () => {
    const calls = [];
    const value = receipt(request({ parent: PARENT }));
    const report = await collectAgentSpawnQuery({
      action: "preview",
      ...request({ worktree: value.plan.request.worktree }),
      // A backend without claims records the Session the caller names.
      parent: { agentId: "agent-lead", session: PARENT },
      prompt,
      backend: backend({ kind: "ssh" }),
      requestBackend: async (_profile, sent) => {
        calls.push(sent);
        return { backend: { id: "remote-a-backend", generation: "g1", protocol: { major: 1, minor: 0 }, capabilities: [] }, result: { schemaVersion: 1, receipt: value } };
      },
    });
    expect(report.kind, JSON.stringify(report)).toBe("dure.agent_spawn.preview");
    expect(calls[0].body.parent).toEqual(PARENT);
    expect("parentAgent" in calls[0].body || "parentClaim" in calls[0].body).toBe(false);
    expect(calls[0].requiredCapabilities).toContain(AGENT_SPAWN_PARENT_LINK_CAPABILITY);
    expect(runReceiptSummary(report).parent).toEqual(PARENT);
  });

  it("refuses a receipt that dropped or changed the requested parent", async () => {
    for (const parent of [undefined, { sessionId: "session-other", workspaceId: PARENT.workspaceId }]) {
      const value = receipt(request(parent ? { parent } : {}));
      const report = await collectAgentSpawnQuery({
        action: "preview",
        ...request({ worktree: value.plan.request.worktree }),
        parent: { session: PARENT },
        prompt,
        backend: backend({ kind: "ssh" }),
        requestBackend: async () => ({ backend: { id: "remote-a-backend", generation: "g1", protocol: { major: 1, minor: 0 }, capabilities: [] }, result: { schemaVersion: 1, receipt: value } }),
      });
      expect(report).toMatchObject({ kind: "dure.agent_spawn.error", error: { code: "backend_agent_spawn_identity_mismatch" } });
    }
  });
});

describe("dure run on a backend that takes parent claims", () => {
  // #1107: the app's Agent list still shows the lead on its launch Session
  // after a CLI rehost; the backend binds it to rehost 1's Session.
  const LAUNCH = { sessionId: "session-lead-launch", workspaceId: PARENT.workspaceId };
  const CURRENT = { sessionId: "session-lead-rehost-1", workspaceId: PARENT.workspaceId };
  const LEAD = { agentId: "agent-lead" };
  const staleLead = {
    id: LEAD.agentId, name: "lead", sessionId: LAUNCH.sessionId,
    runtimeBinding: { source: "local", hostId: "local", ...LAUNCH },
  };

  function previewWith(parent, recorded) {
    const calls = [];
    const value = receipt(request(recorded));
    const report = collectAgentSpawnQuery({
      action: "preview",
      ...request({ worktree: value.plan.request.worktree }),
      parent,
      prompt,
      backend: backend({ capabilities: [AGENT_SPAWN_PARENT_CLAIM_CAPABILITY] }),
      requestBackend: async (_profile, sent) => {
        calls.push(sent);
        return { backend: { id: "local-backend", generation: "g1", protocol: { major: 1, minor: 0 }, capabilities: [] }, result: { schemaVersion: 1, receipt: value } };
      },
    });
    return { calls, report };
  }

  it("names the lead's Agent and lets the backend record the Session it binds now", async () => {
    const { parent } = resolveRunParent({
      selector: "lead", registry: registry([staleLead]),
      backend: backend({ capabilities: [AGENT_SPAWN_PARENT_CLAIM_CAPABILITY] }),
    });
    expect(parent).toEqual({ ...LEAD, session: LAUNCH });
    const { calls, report: pending } = previewWith(parent, { parent: CURRENT, parentAgent: LEAD });
    const report = await pending;
    expect(report.kind, JSON.stringify(report)).toBe("dure.agent_spawn.preview");
    expect(calls[0].body.parentClaim).toEqual({ ...LEAD, session: LAUNCH });
    expect(["parent", "parentAgent"].some((key) => key in calls[0].body)).toBe(false);
    expect(calls[0].requiredCapabilities).toContain(AGENT_SPAWN_PARENT_CLAIM_CAPABILITY);
    expect(calls[0].requiredCapabilities).not.toContain(AGENT_SPAWN_PARENT_LINK_CAPABILITY);
    expect(runReceiptSummary(report)).toMatchObject({ parent: CURRENT, parentAgent: LEAD });
  });

  it("sends a pane's own Session, which the backend records with the Agent bound to it", async () => {
    const { parent, source } = resolveRunParent({
      environment: CALLER_ENV, backend: backend({ capabilities: [AGENT_SPAWN_PARENT_CLAIM_CAPABILITY] }),
    });
    expect({ parent, source }).toEqual({ parent: { session: PARENT }, source: "caller_session" });
    const { calls, report } = previewWith(parent, { parent: PARENT, parentAgent: LEAD });
    expect(runReceiptSummary(await report)).toMatchObject({ parent: PARENT, parentAgent: LEAD });
    expect(calls[0].body.parentClaim).toEqual({ session: PARENT });
  });

  it("accepts what the backend records for an Agent it has no record of", async () => {
    // The claim as an older backend records it: the Session, or the Agent.
    for (const [claim, recorded] of [
      [{ ...LEAD, session: LAUNCH }, { parent: LAUNCH }],
      [LEAD, { parentAgent: LEAD }],
    ]) {
      const { report } = previewWith(claim, recorded);
      expect((await report).kind).toBe("dure.agent_spawn.preview");
    }
  });

  it("refuses a receipt that records another parent than the one claimed", async () => {
    for (const [claim, recorded] of [
      [{ ...LEAD, session: LAUNCH }, { parent: CURRENT, parentAgent: { agentId: "agent-other" } }],
      [{ ...LEAD, session: LAUNCH }, { parent: CURRENT }],
      [{ ...LEAD, session: LAUNCH }, {}],
      [{ session: PARENT }, { parent: CURRENT, parentAgent: LEAD }],
      [{ session: PARENT }, { parentAgent: LEAD }],
    ]) {
      const { report } = previewWith(claim, recorded);
      expect(await report, JSON.stringify({ claim, recorded }))
        .toMatchObject({ kind: "dure.agent_spawn.error", error: { code: "backend_agent_spawn_identity_mismatch" } });
    }
  });

  it("is refused locally when the claim is malformed", async () => {
    for (const claim of [{}, { agentId: "has space" }, { session: { sessionId: "s" } }, { ...LEAD, label: "x" }]) {
      const { calls, report } = previewWith(claim, {});
      expect(await report).toMatchObject({ kind: "dure.agent_spawn.error", error: { code: "agent_spawn_request_invalid" } });
      expect(calls).toEqual([]);
    }
  });
});

describe("dure run from a Chat agent records its Agent", () => {
  const chatAgent = {
    id: PARENT_AGENT.agentId, name: "coordinator", sessionId: PARENT_AGENT.agentId,
    interactionProfile: {
      schemaVersion: 1, kind: "structured_protocol", backendProfileId: "local",
      interactionSessionId: "interaction-coordinator",
    },
  };

  it("takes the caller's Agent before the runtime's own managed Session", () => {
    expect(callerParent(CHAT_CALLER_ENV)).toEqual(PARENT_AGENT);
    expect(callerParent({ DURE_AGENT_ID: PARENT_AGENT.agentId })).toEqual(PARENT_AGENT);
    expect(callerParent(CALLER_ENV)).toEqual(PARENT);
    expect(callerParent({ DURE_AGENT_ID: "has space" })).toBeNull();
    expect(resolveRunParent({ environment: CHAT_CALLER_ENV, backend: backend({ capabilities: BOTH_LINKS }) }))
      .toEqual({ parent: PARENT_AGENT, source: "caller_agent" });
    expect(resolveRunParent({ environment: CHAT_CALLER_ENV, backend: backend({ capabilities: [AGENT_SPAWN_PARENT_CLAIM_CAPABILITY] }) }))
      .toEqual({ parent: PARENT_AGENT, source: "caller_agent" });
  });

  it("records nothing on an older backend, for another backend, or with --no-parent", () => {
    // Without the capability the Run is started unlinked, without failing.
    expect(resolveRunParent({ environment: CHAT_CALLER_ENV, backend: backend() }))
      .toEqual({ parent: undefined, source: "unsupported" });
    expect(resolveRunParent({ environment: CHAT_CALLER_ENV, backend: backend({ kind: "ssh", capabilities: BOTH_LINKS }) }))
      .toEqual({ parent: undefined, source: "none" });
    expect(resolveRunParent({ environment: CHAT_CALLER_ENV, noParent: true, backend: backend({ capabilities: BOTH_LINKS }) }))
      .toEqual({ parent: undefined, source: "none" });
  });

  it("resolves --parent naming a Chat agent to its Agent ID", () => {
    for (const selector of ["coordinator", PARENT_AGENT.agentId]) {
      expect(resolveRunParent({
        selector, registry: registry([chatAgent]), backend: backend({ capabilities: BOTH_LINKS }),
      })).toEqual({ parent: PARENT_AGENT, source: "explicit" });
    }
    expect(() => resolveRunParent({ selector: "coordinator", registry: registry([chatAgent]), backend: backend() }))
      .toThrow(expect.objectContaining({ code: "run_parent_unsupported" }));
    expect(() => resolveRunParent({
      selector: "coordinator", registry: registry([chatAgent]), backend: backend({ kind: "ssh", capabilities: BOTH_LINKS }),
    })).toThrow(expect.objectContaining({ code: "run_parent_backend_mismatch" }));
    const plain = { id: "agent-plain", name: "plain", sessionId: "agent-plain" };
    expect(() => resolveRunParent({ selector: "plain", registry: registry([plain]), backend: backend({ capabilities: BOTH_LINKS }) }))
      .toThrow(expect.objectContaining({ code: "run_parent_not_found" }));
  });

  it("sends the Agent as parentAgent and reads it back from the Run receipt", async () => {
    const calls = [];
    const value = receipt(request({ parentAgent: PARENT_AGENT }));
    const report = await collectAgentSpawnQuery({
      action: "preview",
      ...request({ worktree: value.plan.request.worktree }),
      parent: PARENT_AGENT,
      prompt,
      backend: backend({ capabilities: BOTH_LINKS }),
      requestBackend: async (_profile, sent) => {
        calls.push(sent);
        return { backend: { id: "local-backend", generation: "g1", protocol: { major: 1, minor: 0 }, capabilities: [] }, result: { schemaVersion: 1, receipt: value } };
      },
    });
    expect(report.kind, JSON.stringify(report)).toBe("dure.agent_spawn.preview");
    expect(calls[0].body.parentAgent).toEqual(PARENT_AGENT);
    expect("parent" in calls[0].body).toBe(false);
    expect(calls[0].requiredCapabilities).toContain(AGENT_SPAWN_PARENT_AGENT_CAPABILITY);
    expect(calls[0].requiredCapabilities).not.toContain(AGENT_SPAWN_PARENT_LINK_CAPABILITY);
    expect(runReceiptSummary(report)).toMatchObject({ parent: null, parentAgent: PARENT_AGENT });
  });

  it("refuses a receipt that dropped the requested parent Agent", async () => {
    const value = receipt(request({}));
    const report = await collectAgentSpawnQuery({
      action: "preview",
      ...request({ worktree: value.plan.request.worktree }),
      parent: PARENT_AGENT,
      prompt,
      backend: backend({ capabilities: BOTH_LINKS }),
      requestBackend: async () => ({ backend: { id: "local-backend", generation: "g1", protocol: { major: 1, minor: 0 }, capabilities: [] }, result: { schemaVersion: 1, receipt: value } }),
    });
    expect(report).toMatchObject({ kind: "dure.agent_spawn.error", error: { code: "backend_agent_spawn_identity_mismatch" } });
  });

  it("lists the Runs a Chat agent started as its children", async () => {
    const runs = [
      run("a", { parent: undefined, parentAgent: PARENT_AGENT }),
      run("b", { parent: undefined, parentAgent: { agentId: "agent-other" } }),
      run("c"),
    ];
    const listRuns = vi.fn(async () => ({ page: { schemaVersion: 1, runs, nextCursor: null } }));
    const listed = await listChildRuns({ parent: PARENT_AGENT, backend: backend(), listRuns });
    expect(listed.children.map((child) => child.name)).toEqual(["a"]);
    const bySession = await listChildRuns({ parent: PARENT, backend: backend(), listRuns });
    expect(bySession.children.map((child) => child.name)).toEqual(["c"]);
  });

  it("waits on a Chat agent's own children from its tool shell", async () => {
    const runs = [run("a", { parent: undefined, parentAgent: PARENT_AGENT, sessionId: undefined })];
    const listRuns = vi.fn(async () => ({ page: { schemaVersion: 1, runs, nextCursor: null } }));
    const report = await collectWait(parseWaitArguments(["--children", "all", "--timeout", "5"]), {
      backend: null, runBackend: async () => backend(), environment: CHAT_CALLER_ENV, listRuns,
      querySession: vi.fn(), now: () => 0, pause: async () => {},
    });
    // The link is found; observing a chat child's turns is a later step.
    expect(report).toMatchObject({
      target: { parent: PARENT_AGENT },
      state: "unknown", exitCode: 2, error: { code: "wait_children_unobservable" },
    });
  });
});

function run(name, overrides = {}) {
  return {
    agentId: `agent-${name}`, operationId: `spawn-${name}`, name, providerId: "claude",
    workspaceId: `workspace-${name}`, projectId: "dure", launchState: "succeeded",
    createdAtMs: 1, updatedAtMs: 1, sessionId: `session-${name}`, parent: PARENT, ...overrides,
  };
}

function session(runtime = {}, overrides = {}) {
  return {
    session: projectSession(hmuxSession(1, {
      agentRuntimeState: {
        terminal_epoch: "terminal-1", revision: "1", observed_through_output_seq: "12",
        lifecycle: "running", activity: "working", attention: "none", attention_id: null,
        source: "provider_event", turn_completed_count: "0", ...runtime,
      },
      ...overrides,
    }), 1000),
  };
}

describe("children of a parent", () => {
  it("lists only Runs whose recorded parent is exactly this Session, across pages", async () => {
    const pages = [
      { runs: [run("a"), run("b", { parent: { ...PARENT, workspaceId: "workspace-other" } })], nextCursor: "spawn-b" },
      { runs: [run("c"), run("d", { parent: undefined })], nextCursor: null },
    ];
    const listRuns = vi.fn(async ({ cursor }) => ({ page: { schemaVersion: 1, ...pages[cursor ? 1 : 0] } }));
    const listed = await listChildRuns({ parent: PARENT, backend: backend(), listRuns });
    expect(listed.children.map((child) => child.name)).toEqual(["a", "c"]);
    expect(listRuns).toHaveBeenCalledTimes(2);
  });

  it("settles a child only on Host-reported evidence", () => {
    expect(classifyChild(run("a", { launchState: "applying" }))).toEqual({ state: "launching" });
    expect(classifyChild(run("a", { launchState: "failed" }))).toEqual({ state: "launch_failed" });
    expect(classifyChild(run("a", { launchState: "prompt_delivery_uncertain" }))).toEqual({ state: "launch_incomplete" });
    expect(classifyChild(run("a", { sessionId: undefined }))).toMatchObject({ state: "unobservable", reason: "chat_runtime" });
    expect(classifyChild(run("a"), session())).toMatchObject({ state: "working" });
    // Idle before its first turn completes is not a finished turn.
    expect(classifyChild(run("a"), session({ activity: "waiting" }))).toMatchObject({ state: "working" });
    expect(classifyChild(run("a"), session({ activity: "waiting", turn_completed_count: "1" })))
      .toMatchObject({ state: "turn_completed", turnCompletedCount: "1" });
    expect(classifyChild(run("a"), session({ activity: "working", background_work: true, turn_completed_count: "1" })))
      .toMatchObject({ state: "working" });
    expect(classifyChild(run("a"), session({ attention: "approval_required", attention_id: "approval-1" })))
      .toMatchObject({ state: "attention_required", attention: "approval_required" });
    expect(classifyChild(run("a"), session({ lifecycle: "exited" }))).toMatchObject({ state: "exited" });
    expect(classifyChild(run("a"), { error: { code: "hmux_session_query_timeout" } }))
      .toMatchObject({ state: "working", reason: "observation_unavailable" });
  });
});

/** A children wait outside the app: Sessions are read locally, and the Run
 * records come from `runsBackend`. */
function waitFor(mode, runs, sessions, { backend: runsBackend = backend(), ...adapters } = {}) {
  let elapsed = 0;
  const querySession = vi.fn(async ({ sessionId }) => {
    const reports = sessions[sessionId];
    const index = Math.min(querySession.mock.calls.filter(([call]) => call.sessionId === sessionId).length - 1, reports.length - 1);
    return reports[index];
  });
  const listRuns = vi.fn(async () => ({ page: { schemaVersion: 1, runs, nextCursor: null } }));
  return {
    querySession,
    listRuns,
    result: collectWait(parseWaitArguments(["--children", ...[mode].flat(), "--timeout", "5"]), {
      backend: null, runBackend: async () => runsBackend, environment: CALLER_ENV, querySession, listRuns,
      now: () => elapsed, pause: async (ms) => { elapsed += ms; }, ...adapters,
    }),
  };
}

describe("dure wait --children", () => {
  const idle = session({ activity: "waiting", turn_completed_count: "1" });

  it("waits until every child settles", async () => {
    const { result, querySession } = waitFor("all", [run("a"), run("b")], {
      "session-a": [idle],
      "session-b": [session(), session(), idle],
    });
    const report = await result;
    expect(report).toMatchObject({
      apiVersion: "dure.wait/v1", subject: "children", state: "completed", exitCode: 0,
      target: { parent: PARENT, mode: "all" },
    });
    expect(report.observation.children.map((child) => [child.name, child.state]))
      .toEqual([["a", "turn_completed"], ["b", "turn_completed"]]);
    expect(querySession.mock.calls.filter(([call]) => call.sessionId === "session-b")).toHaveLength(3);
  });

  it("returns on the first settled child with any", async () => {
    const { result } = waitFor("any", [run("a"), run("b")], {
      "session-a": [session()],
      "session-b": [idle],
    });
    expect(await result).toMatchObject({ state: "completed", exitCode: 0 });
  });

  it("exits 1 when a settled child needs action", async () => {
    const { result } = waitFor("all", [run("a"), run("b", { launchState: "failed" })], {
      "session-a": [session({ attention: "input_required", attention_id: "input-1" })],
    });
    expect(await result).toMatchObject({ state: "failed", exitCode: 1, error: { code: "wait_children_action_required" } });
  });

  it("re-reads Run records while a child is still launching", async () => {
    const launching = [run("a", { launchState: "applying" })];
    const launched = [run("a")];
    const listRuns = vi.fn()
      .mockResolvedValueOnce({ page: { schemaVersion: 1, runs: launching, nextCursor: null } })
      .mockResolvedValue({ page: { schemaVersion: 1, runs: launched, nextCursor: null } });
    const { result } = waitFor("all", launching, { "session-a": [idle] }, { listRuns });
    expect(await result).toMatchObject({ state: "completed", exitCode: 0 });
    expect(listRuns).toHaveBeenCalledTimes(2);
  });

  it("reports unknown instead of waiting on children it can't observe", async () => {
    const { result } = waitFor("all", [run("a"), run("b", { sessionId: undefined })], { "session-a": [idle] });
    expect(await result).toMatchObject({ state: "unknown", exitCode: 2, error: { code: "wait_children_unobservable" } });
  });

  it("reports a parent without linked children", async () => {
    const { result } = waitFor("all", [run("x", { parent: undefined })], {});
    expect(await result).toMatchObject({ state: "unknown", exitCode: 2, error: { code: "wait_children_not_found" } });
  });

  it("times out without inferring an outcome", async () => {
    const { result } = waitFor("all", [run("a")], { "session-a": [session()] });
    expect(await result).toMatchObject({ state: "unknown", exitCode: 124, error: { code: "wait_timeout" } });
  });

  it("needs a parent outside an agent's terminal", async () => {
    const { result } = waitFor("all", [run("a")], {}, { environment: {} });
    expect(await result).toMatchObject({ state: "unknown", exitCode: 2, error: { code: "wait_arguments_invalid" } });
  });

  it("parses the children target", () => {
    expect(parseWaitArguments(["--children", "any", "session-lead", "--workspace", "workspace-lead"]))
      .toMatchObject({ subject: "children", childrenMode: "any", query: "session-lead", workspaceId: "workspace-lead" });
    expect(() => parseWaitArguments(["--children", "some"])).toThrow(/--children next, any or all/);
    expect(() => parseWaitArguments(["--children", "all", "--workspace", "w"])).toThrow(/--workspace/);
    expect(() => parseWaitArguments(["--children", "all", "--operation-id", "spawn-1"]))
      .toThrow("A wait has one target: give one of --children, --operation-id.");
  });
});

const OBSERVES = [AGENT_SPAWN_PARENT_LINK_CAPABILITY, AGENT_SPAWN_CONVERSATION_OBSERVATION_CAPABILITY];

function conversation(overrides = {}) {
  return {
    state: "observed", interactionSessionId: "chat-a", timelineEpoch: "timeline-a",
    activity: "working", attention: "none", quiescent: false, turnCompletedSequence: null,
    ...overrides,
  };
}

const finishedTurn = (sequence) => conversation({ activity: "waiting", quiescent: true, turnCompletedSequence: sequence });

function observeRunFrom(byOperation) {
  const calls = {};
  return vi.fn(async ({ operationId }) => {
    const readings = byOperation[operationId];
    const index = Math.min(calls[operationId] = (calls[operationId] ?? -1) + 1, readings.length - 1);
    return readings[index];
  });
}

describe("chat-runtime children", () => {
  it("settles a chat child from the backend's reading of its conversation", () => {
    const chat = run("a", { sessionId: undefined });
    expect(classifyChild(chat, undefined, conversation())).toEqual({ state: "working", turnCompletedSequence: null });
    // Quiet before its first finished turn is not a finished turn.
    expect(classifyChild(chat, undefined, conversation({ activity: "waiting", quiescent: true })))
      .toMatchObject({ state: "working" });
    expect(classifyChild(chat, undefined, finishedTurn("7")))
      .toEqual({ state: "turn_completed", turnCompletedSequence: "7" });
    expect(classifyChild(chat, undefined, conversation({ attention: "approval_required", turnCompletedSequence: "7" })))
      .toEqual({ state: "attention_required", attention: "approval_required", turnCompletedSequence: "7" });
    expect(classifyChild(chat, undefined, { state: "stopped" })).toEqual({ state: "exited" });
    expect(classifyChild(chat, undefined, { state: "unavailable", errorCode: "agent_runtime_observation_store_failed" }))
      .toEqual({ state: "working", reason: "observation_unavailable" });
    // A terminal child that moved into Chat is read through its conversation.
    expect(classifyChild(run("b"), session({ lifecycle: "exited" }), finishedTurn("3")))
      .toMatchObject({ state: "turn_completed" });
    // Without an observation it stays unobservable, as on an older backend.
    expect(classifyChild(chat, undefined, null)).toMatchObject({ state: "unobservable", reason: "chat_runtime" });
  });

  it("waits on chat children through their conversation, and terminal children through the Host", async () => {
    const observeRun = observeRunFrom({
      "spawn-a": [conversation(), conversation({ attention: "approval_required" })],
      "spawn-b": [null],
    });
    const { result, querySession } = waitFor("all", [run("a", { sessionId: undefined }), run("b")], {
      "session-b": [session({ activity: "waiting", turn_completed_count: "1" })],
    }, { backend: backend({ capabilities: OBSERVES }), observeRun });
    const report = await result;
    expect(report).toMatchObject({ state: "failed", exitCode: 1, error: { code: "wait_children_action_required" } });
    expect(report.observation.children.map((child) => [child.name, child.state]))
      .toEqual([["a", "attention_required"], ["b", "turn_completed"]]);
    expect(querySession.mock.calls.map(([call]) => call.sessionId)).toEqual(["session-b", "session-b"]);
    expect(observeRun).toHaveBeenCalledWith(expect.objectContaining({ operationId: "spawn-a" }));
  });

  it("settles any on a chat child that finished a turn", async () => {
    const observeRun = observeRunFrom({ "spawn-a": [conversation(), finishedTurn("4")] });
    const { result } = waitFor("any", [run("a", { sessionId: undefined })], {},
      { backend: backend({ capabilities: OBSERVES }), observeRun });
    const report = await result;
    expect(report).toMatchObject({ state: "completed", exitCode: 0 });
    expect(report.observation.children[0]).toMatchObject({ state: "turn_completed", turnCompletedSequence: "4" });
  });

  it("keeps today's unobservable result on a backend without the observation", async () => {
    const observeRun = vi.fn();
    const { result } = waitFor("all", [run("a", { sessionId: undefined })], {}, { observeRun });
    expect(await result).toMatchObject({ state: "unknown", exitCode: 2, error: { code: "wait_children_unobservable" } });
    expect(observeRun).not.toHaveBeenCalled();
  });
});

function waitOnAgent(selector, readings, { capabilities = OBSERVES, registry: agents, runs = [run("a", { sessionId: undefined })], ...adapters } = {}) {
  let elapsed = 0;
  const observeRun = vi.fn(async () => readings[Math.min(observeRun.mock.calls.length - 1, readings.length - 1)]);
  const listRuns = vi.fn(async ({ selector: wanted }) => ({
    page: { schemaVersion: 1, runs: runs.filter((entry) => [entry.agentId, entry.name, entry.operationId].includes(wanted)), nextCursor: null },
  }));
  const querySession = vi.fn(async () => session({ activity: "waiting", turn_completed_count: "2" }));
  return {
    observeRun, listRuns, querySession,
    result: collectWait(parseWaitArguments([selector, "--timeout", "5"]), {
      backend: backend({ capabilities }), registry: agents, observeRun, listRuns, querySession,
      now: () => elapsed, pause: async (ms) => { elapsed += ms; }, ...adapters,
    }),
  };
}

describe("dure wait <chat agent>", () => {
  it("ends promptly without guessing why Dure stopped observing the chat", async () => {
    const { result, observeRun } = waitOnAgent("agent-a", [{ state: "stopped" }]);
    expect(await result).toMatchObject({
      state: "unknown", exitCode: 2, durationMs: 0,
      error: { code: "wait_response_exited", message: "The agent's chat runtime stopped without an observed response completion; its response outcome is unknown." },
    });
    expect(observeRun.mock.calls.length).toBeLessThanOrEqual(2);
  });

  it("completes when the agent's next turn finishes after the wait started", async () => {
    const { result, observeRun } = waitOnAgent("agent-a", [
      finishedTurn("4"), finishedTurn("4"), conversation({ turnCompletedSequence: "4" }), finishedTurn("9"),
    ]);
    const report = await result;
    expect(report).toMatchObject({
      subject: "response", state: "completed", exitCode: 0,
      target: { agentId: "agent-a", operationId: "spawn-a", interactionSessionId: "chat-a", timelineEpoch: "timeline-a", afterTurnSequence: "4" },
      observation: { turnCompletedSequence: "9" },
    });
    expect(observeRun).toHaveBeenCalledTimes(4);
  });

  it("counts a turn that finishes between resolving the Chat agent and polling it", async () => {
    const { result } = waitOnAgent("agent-a", [conversation(), finishedTurn("2")]);
    expect(await result).toMatchObject({
      state: "completed", exitCode: 0, target: { afterTurnSequence: null }, observation: { turnCompletedSequence: "2" },
    });
  });

  it("rejects a conversation replaced between resolving the Chat agent and polling it", async () => {
    const replacement = { interactionSessionId: "chat-b", timelineEpoch: "timeline-b" };
    const { result } = waitOnAgent("agent-a", [
      conversation(), conversation(replacement), { ...finishedTurn("2"), ...replacement },
    ]);
    expect(await result).toMatchObject({
      exitCode: 2, error: { code: "wait_generation_changed" }, target: { interactionSessionId: "chat-a" },
    });
  });

  it("completes on the first finished turn of a conversation that had none", async () => {
    const { result } = waitOnAgent("a", [conversation(), conversation(), finishedTurn("2")], {
      registry: registry([{ id: "agent-a", name: "a" }]),
    });
    expect(await result).toMatchObject({ state: "completed", target: { agentId: "agent-a", afterTurnSequence: null } });
  });

  it("returns when the agent needs a person, stopped, or its conversation was replaced", async () => {
    const asking = waitOnAgent("agent-a", [conversation(), conversation({ attention: "input_required" })]);
    expect(await asking.result).toMatchObject({ state: "unknown", exitCode: 2, error: { code: "wait_response_attention_required" } });
    const stopped = waitOnAgent("agent-a", [conversation(), { state: "stopped" }]);
    expect(await stopped.result).toMatchObject({ state: "unknown", exitCode: 2, error: { code: "wait_response_exited" } });
    const replaced = waitOnAgent("agent-a", [conversation(), conversation(), conversation({ interactionSessionId: "chat-b" })]);
    expect(await replaced.result).toMatchObject({ state: "unknown", exitCode: 2, error: { code: "wait_generation_changed" } });
  });

  it("keeps waiting through a failed read or a runtime switch in progress", async () => {
    const { result } = waitOnAgent("agent-a", [
      conversation(), conversation(), { state: "unavailable", errorCode: "agent_conversation_observation_unavailable" }, null, finishedTurn("1"),
    ]);
    expect(await result).toMatchObject({ state: "completed", exitCode: 0 });
  });

  it("finds the agent on the default backend when no backend was selected and the app's list names no Session", async () => {
    const runBackend = vi.fn(async () => backend({ capabilities: OBSERVES }));
    const chat = waitOnAgent("a", [conversation(), conversation(), finishedTurn("1")], { backend: null, runBackend });
    expect(await chat.result).toMatchObject({ state: "completed", backendId: "local", target: { agentId: "agent-a" } });
    expect(runBackend).toHaveBeenCalledOnce();

    const bound = vi.fn();
    const binding = { source: "local", hostId: "local", sessionId: "session-a", workspaceId: "workspace-a" };
    const inApp = waitOnAgent("a", [], { backend: null, runBackend: bound, registry: registry([{ id: "agent-a", name: "a", runtimeBinding: binding }]) });
    await inApp.result;
    expect(bound).not.toHaveBeenCalled();
    expect(inApp.querySession).toHaveBeenCalledWith(expect.objectContaining({ sessionId: "session-a", backend: null }));

    const missing = Object.assign(new Error("No backend profile is configured."), { code: "backend_profiles_config_missing" });
    const unreachable = waitOnAgent("a", [], { backend: null, runBackend: async () => ({ error: missing }) });
    expect(await unreachable.result).toMatchObject({ state: "unknown", exitCode: 2, error: { code: "backend_profiles_config_missing" } });

    const unlisted = waitOnAgent("a", [], {
      backend: null, runBackend, listRuns: async () => ({ error: { code: "backend_transport_failed", message: "Listing failed." } }),
    });
    expect(await unlisted.result).toMatchObject({ backendId: "local", error: { code: "backend_transport_failed" } });
  });

  it("names the backend it searched when no Run matches and the app's list is unavailable", async () => {
    const { result, observeRun } = waitOnAgent("typo", []);
    expect(await result).toMatchObject({ state: "unknown", exitCode: 2, backendId: "local", error: {
      code: "wait_arguments_invalid", message: expect.stringContaining("No Run record on backend local matches typo"),
    } });
    expect(observeRun).not.toHaveBeenCalled();
  });

  it("reads a Run with nothing to observe yet as unavailable, not as a missing name", async () => {
    const { result } = waitOnAgent("a", [null]);
    expect(await result).toMatchObject({ state: "unknown", exitCode: 2, error: { code: "wait_runtime_unavailable" } });
  });

  it("reads a terminal Run without the app through the Session it started in", async () => {
    const { result, querySession } = waitOnAgent("agent-b", [null], { runs: [run("b")] });
    await result;
    expect(querySession).toHaveBeenCalledWith(expect.objectContaining({ sessionId: "session-b", workspaceId: "workspace-b" }));
  });

  it("refuses terminal resume flags for a chat agent", async () => {
    let elapsed = 0;
    const report = await collectWait(parseWaitArguments(["agent-a", "--after-turn", "1", "--terminal-epoch", "t", "--timeout", "5"]), {
      backend: backend({ capabilities: OBSERVES }), observeRun: async () => conversation(),
      listRuns: async () => ({ page: { schemaVersion: 1, runs: [run("a", { sessionId: undefined })], nextCursor: null } }),
      now: () => elapsed, pause: async (ms) => { elapsed += ms; },
    });
    expect(report).toMatchObject({ state: "unknown", exitCode: 2, error: { code: "wait_arguments_invalid" } });
  });

  it("behaves as today on a backend without the observation", async () => {
    const withoutApp = waitOnAgent("agent-a", [], { capabilities: [] });
    expect(await withoutApp.result).toMatchObject({ state: "unknown", exitCode: 2, error: { code: "wait_arguments_invalid", message: expect.stringContaining("name projection") } });
    const chatInApp = waitOnAgent("agent-a", [], { capabilities: [], registry: registry([{ id: "agent-a", name: "a" }]) });
    expect(await chatInApp.result).toMatchObject({ error: { code: "wait_runtime_unavailable" } });
    expect(withoutApp.listRuns).not.toHaveBeenCalled();
    expect(chatInApp.observeRun).not.toHaveBeenCalled();
  });
});

describe("the Run observation request", () => {
  const profileBackend = backend({ capabilities: OBSERVES });

  it("asks agent_spawn.status for the conversation and validates the answer", async () => {
    const sent = [];
    const observed = await readRunConversation({
      backend: profileBackend, operationId: "spawn-a", deadlineMs: 900,
      requestBackend: async (_profile, request, options) => {
        sent.push({ request, options });
        return { result: { schemaVersion: 1, receipt: { operationId: "spawn-a" }, conversation: finishedTurn("5") } };
      },
    });
    expect(observed).toEqual(finishedTurn("5"));
    expect(sent[0].request).toMatchObject({
      operation: "agent_spawn.status",
      requiredCapabilities: ["agent_spawn.status", AGENT_SPAWN_CONVERSATION_OBSERVATION_CAPABILITY],
      body: { schemaVersion: 1, operationId: "spawn-a", observeConversation: true },
    });
    expect(sent[0].options.deadlineMs).toBe(900);
    expect(backendObservesRunConversations(profileBackend)).toBe(true);
    expect(backendObservesRunConversations(backend())).toBe(false);
  });

  it("reads no conversation as null and refuses a malformed one", async () => {
    const answer = (result) => readRunConversation({ backend: profileBackend, operationId: "spawn-a", requestBackend: async () => ({ result }) });
    expect(await answer({ schemaVersion: 1, receipt: { operationId: "spawn-a" }, conversation: null })).toBeNull();
    for (const result of [
      { schemaVersion: 1, receipt: { operationId: "spawn-other" }, conversation: null },
      { schemaVersion: 1, receipt: { operationId: "spawn-a" }, conversation: { ...finishedTurn("5"), extra: true } },
      { schemaVersion: 1, receipt: { operationId: "spawn-a" }, conversation: finishedTurn("-1") },
      { schemaVersion: 1, receipt: { operationId: "spawn-a" }, conversation: conversation({ attention: "maybe" }) },
    ]) {
      await expect(answer(result)).rejects.toMatchObject({ code: "runs_response_invalid" });
    }
  });
});

const REPORTS = [AGENT_SPAWN_PARENT_LINK_CAPABILITY, AGENT_SPAWN_CHILDREN_CAPABILITY];

const page = (runs, nextCursor = null) => ({ schemaVersion: 1, runs, nextCursor });

/** A Run as a backend with agent_spawn.children.v1 lists it. */
const reported = (name, settlement, overrides = {}) => run(name, { settlement, ...overrides });

function waitOnReported(mode, polls, adapters = {}) {
  let elapsed = 0;
  const read = vi.fn(async () => {
    const poll = polls[Math.min(read.mock.calls.length - 1, polls.length - 1)];
    return Array.isArray(poll) ? { children: poll } : poll;
  });
  const fallback = { listRuns: vi.fn(), querySession: vi.fn(), observeRun: vi.fn() };
  return {
    read, fallback,
    result: collectWait(parseWaitArguments(["--children", ...[mode].flat(), "--timeout", "5"]), {
      backend: null, runBackend: async () => backend({ capabilities: REPORTS }), environment: CALLER_ENV,
      readChildren: read, ...fallback, now: () => elapsed, pause: async (ms) => { elapsed += ms; }, ...adapters,
    }),
  };
}

describe("dure wait --children on a backend that reports its children", () => {
  it("settles each child where the backend says it stands, under the same state names", async () => {
    const { result, read, fallback } = waitOnReported("all", [
      [reported("a", { state: "working", turnCompletedCount: "0" }),
        reported("b", { state: "unavailable", errorCode: "hmux_descriptor_timeout" })],
      [reported("a", { state: "turn_completed", turnCompletedCount: "1" }),
        reported("b", { state: "turn_completed", turnCompletedSequence: "9" }, { sessionId: undefined })],
    ]);
    const report = await result;
    expect(report).toMatchObject({ state: "completed", exitCode: 0, target: { parent: PARENT, mode: "all" } });
    expect(report.observation.children).toEqual([
      { agentId: "agent-a", name: "a", operationId: "spawn-a", sessionId: "session-a", workspaceId: "workspace-a",
        launchState: "succeeded", state: "turn_completed", turnCompletedCount: "1" },
      { agentId: "agent-b", name: "b", operationId: "spawn-b", sessionId: null, workspaceId: "workspace-b",
        launchState: "succeeded", state: "turn_completed", turnCompletedSequence: "9" },
    ]);
    expect(read).toHaveBeenCalledTimes(2);
    expect(read).toHaveBeenCalledWith(expect.objectContaining({ parent: PARENT, deadlineMs: 2500 }));
    // The CLI no longer lists every Run or reads any child itself.
    for (const adapter of Object.values(fallback)) expect(adapter).not.toHaveBeenCalled();
  });

  it("keeps waiting through a failed reading and counts a stopped child as exited", async () => {
    const { result } = waitOnReported("all", [
      [reported("a", { state: "unavailable", errorCode: "hmux_descriptor_timeout" })],
      [reported("a", { state: "stopped" })],
    ]);
    const report = await result;
    expect(report).toMatchObject({ state: "completed", exitCode: 0 });
    expect(report.observation.children[0]).toMatchObject({ state: "exited" });
  });

  it("exits 1 and names what a child that needs action waits on", async () => {
    for (const waiting of ["input_required", "dialog_open", "held_prompts", "approval_required", "error"]) {
      const { result } = waitOnReported("any", [[
        reported("a", { state: "working", turnCompletedCount: "1" }),
        reported("b", { state: waiting, turnCompletedCount: "2" }),
      ]]);
      const report = await result;
      expect(report).toMatchObject({ state: "failed", exitCode: 1, error: { code: "wait_children_action_required" } });
      expect(report.observation.children[1]).toMatchObject({ state: "attention_required", attention: waiting });
    }
  });

  it("reads a launch from the Run record and reports children it can't observe as unknown", async () => {
    const launching = waitOnReported("all", [
      [run("a", { launchState: "applying" })],
      [reported("a", { state: "exited", turnCompletedCount: "1" })],
    ]);
    expect(await launching.result).toMatchObject({ state: "completed", exitCode: 0 });

    const failed = waitOnReported("all", [[run("a", { launchState: "prompt_delivery_uncertain" })]]);
    expect(await failed.result).toMatchObject({ state: "failed", exitCode: 1 });

    const unobservable = waitOnReported("all", [[
      run("a", { launchState: "failed" }),
      reported("b", { state: "unobservable", turnCompletedCount: null }),
    ]]);
    const report = await unobservable.result;
    expect(report).toMatchObject({ state: "unknown", exitCode: 2, error: { code: "wait_children_unobservable" } });
    expect(report.observation.children[1]).toMatchObject({ state: "unobservable", reason: "response_observation_missing" });
  });

  it("retries a timed-out read and reports a parent without children or a refused listing", async () => {
    const retried = waitOnReported("all", [
      { error: { code: "backend_transport_timeout" } },
      [reported("a", { state: "turn_completed", turnCompletedCount: "1" })],
    ]);
    expect(await retried.result).toMatchObject({ state: "completed", exitCode: 0 });
    expect(retried.read).toHaveBeenCalledTimes(2);

    const none = waitOnReported("all", [[]]);
    expect(await none.result).toMatchObject({ state: "unknown", exitCode: 2, error: { code: "wait_children_not_found" } });

    const invalid = waitOnReported("all", [[]], {
      readChildren: vi.fn(async () => { throw Object.assign(new Error("bad"), { code: "runs_response_invalid" }); }),
    });
    expect(await invalid.result).toMatchObject({ state: "unknown", exitCode: 2, error: { code: "runs_response_invalid" } });
  });

  it("reads each child itself on a backend without agent_spawn.children.v1", async () => {
    const read = vi.fn();
    const { result, listRuns } = waitFor("all", [run("a")], {
      "session-a": [session({ activity: "waiting", turn_completed_count: "1" })],
    }, { readChildren: read });
    expect(await result).toMatchObject({ state: "completed", exitCode: 0 });
    expect(read).not.toHaveBeenCalled();
    expect(listRuns).toHaveBeenCalled();
  });
});

describe("dure wait --children next", () => {
  const chat = (name, settlement) => reported(name, settlement, { sessionId: undefined });
  const finished = (name, sequence) => chat(name, { state: "turn_completed", turnCompletedSequence: sequence });
  const working = (name, sequence) => chat(name, { state: "working", turnCompletedSequence: sequence });

  it.each(["next", "all"])("counts a chat exit once and reports only exited for %s", async (mode) => {
    const done = finished("a", "5");
    const first = await waitOnReported("any", [[done, working("b", null)]]).result;
    const after = mode === "next" ? ["--after", first.observation.cursor] : [];
    const exit = { ...chat("b", { state: "exited", turnCompletedSequence: null }), outcomeId: "1".repeat(32) };
    const readChildren = vi.fn(async () => ({ children: [done, exit] }));
    let text = "";
    const code = await runWaitCommand(["--children", mode, ...after, "--timeout", "0"], {
      resolveContext: async () => ({ backend: backend({ capabilities: REPORTS }), environment: CALLER_ENV, readChildren }),
      output: (chunk) => { text += chunk; },
    });
    expect(code).toBe(0);
    expect(readChildren).toHaveBeenCalledTimes(1);
    expect(text).toMatch(/^  b\t[^\t\n]+\texited$/mu);
    expect(text).not.toContain("response outcome is unknown");
    const cursor = text.match(/--after (\S+)/u)[1];
    const same = waitOnReported(["next", "--after", cursor], [[done, exit]]);
    expect(await same.result).toMatchObject({ exitCode: 124 });
  });
  const cursorOf = (marks) => `c1.${Buffer.from(JSON.stringify(marks)).toString("base64url")}`;

  it("resumes a large legacy history with a fixed-size cursor and notices only new exits", async (t) => {
    const home = mkdtempDisposableSync(join(tmpdir(), "children-wait-"));
    t.onTestFinished(() => home.remove());
    const environment = { ...CALLER_ENV, DURE_HOME: home.path };
    const exited = Array.from({ length: 1000 }, (_, index) => reported(String(index), { state: "exited" }));
    const legacy = cursorOf(Object.fromEntries(exited.slice(0, 100).map((child) =>
      [child.operationId, ["~exited/" + child.sessionId]])));
    const resume = (cursor, children) =>
      waitOnReported(["next", "--after", cursor], [children], { environment }).result;

    const quiet = await resume(legacy, exited.slice(0, 100));
    expect(quiet.exitCode).toBe(124);
    const first = quiet.observation.cursor;
    expect(first).toMatch(/^c2\.[a-f0-9]{64}$/u);
    const more = await resume(first, exited);
    expect(more.exitCode).toBe(0);
    expect(more.observation.cursor).toHaveLength(first.length);
    expect((await resume(more.observation.cursor, exited)).exitCode).toBe(124);
    expect((await resume(first, exited.slice(0, 100))).exitCode).toBe(124);
    expect(await resume("c2." + "0".repeat(64), exited)).toMatchObject({
      exitCode: 2, error: { code: "wait_cursor_unavailable" },
    });
  });

  it("retires week-old snapshots on write but keeps one a wait just resumed", async (t) => {
    const home = mkdtempDisposableSync(join(tmpdir(), "children-wait-"));
    t.onTestFinished(() => home.remove());
    const environment = { ...CALLER_ENV, DURE_HOME: home.path };
    const exited = Array.from({ length: 32 }, (_, index) => reported(String(index), { state: "exited" }));
    const snapshot = async (children) => {
      const { observation } = await waitOnReported("any", [children], { environment }).result;
      const file = join(home.path, "cache", "children-wait", observation.cursor.slice(3) + ".json");
      return { file, cursor: observation.cursor };
    };
    const stale = await snapshot(exited.slice(0, 16));
    const active = await snapshot(exited.slice(0, 24));
    const old = new Date(Date.now() - 8 * 24 * 60 * 60 * 1000);
    for (const { file } of [active, stale]) utimesSync(file, old, old);
    const report = await waitOnReported(["next", "--after", active.cursor], [exited], { environment }).result;
    expect(report.exitCode).toBe(0);
    expect(existsSync(stale.file)).toBe(false);
    expect(existsSync(active.file)).toBe(true);
  });

  it("does not print a cursor too long to resume when the cache is unavailable", async (t) => {
    const home = mkdtempDisposableSync(join(tmpdir(), "children-wait-"));
    t.onTestFinished(() => home.remove());
    writeFileSync(join(home.path, "cache"), "not a directory");
    const environment = { ...CALLER_ENV, DURE_HOME: home.path };
    const exited = Array.from({ length: 1000 }, (_, index) => reported("worker-" + index, { state: "exited" }));
    const report = await waitOnReported("any", [exited], { environment }).result;
    expect(report).toMatchObject({
      exitCode: 0, observation: { cursor: null }, diagnostic: { code: "wait_cursor_unavailable" },
    });
    expect(report.observation.children).toHaveLength(1000);
  });

  it("waits past a child that stays settled, where any returns at once, until a child settles anew", async () => {
    const any = waitOnReported("any", [[finished("a", "5"), working("b", "2")]]);
    expect(await any.result).toMatchObject({ state: "completed", exitCode: 0 });
    expect(any.read).toHaveBeenCalledTimes(1);

    const next = waitOnReported("next", [
      [finished("a", "5"), working("b", "2")],
      [finished("a", "5"), working("b", "2")],
      [finished("a", "6"), working("b", "2")],
    ]);
    const report = await next.result;
    expect(report).toMatchObject({ state: "completed", exitCode: 0, target: { parent: PARENT, mode: "next" } });
    expect(report.observation.children[0]).toMatchObject({ name: "a", state: "turn_completed", turnCompletedSequence: "6" });
    expect(next.read).toHaveBeenCalledTimes(3);

    const quiet = waitOnReported("next", [[finished("a", "5"), working("b", "2")]]);
    const timedOut = await quiet.result;
    expect(timedOut).toMatchObject({ state: "unknown", exitCode: 124, error: { code: "wait_timeout" } });
    expect(timedOut.observation.cursor).toMatch(/^c1\.[\w-]+$/u);
  });

  it("without outcome IDs, counts a child that settles again after working, but not after a failed reading", async () => {
    const asks = chat("a", { state: "input_required", turnCompletedSequence: "3" });
    const { result, read } = waitOnReported("next", [
      [asks],
      [chat("a", { state: "unavailable", errorCode: "child_settlement_timeout" })],
      [asks],
      [working("a", "3")],
      [asks],
    ]);
    expect(await result).toMatchObject({ state: "failed", exitCode: 1, error: { code: "wait_children_action_required" } });
    expect(read).toHaveBeenCalledTimes(5);
  });

  it("counts a child that settles differently, and a new child that settles", async () => {
    const differently = waitOnReported("next", [
      [finished("a", "5")],
      [chat("a", { state: "approval_required", turnCompletedSequence: "5" })],
    ]);
    const report = await differently.result;
    expect(report).toMatchObject({ state: "failed", exitCode: 1 });
    expect(report.observation.children[0]).toMatchObject({ state: "attention_required", attention: "approval_required" });

    const added = waitOnReported("next", [[working("a", "1")], [working("a", "1"), run("c", { launchState: "failed" })]]);
    expect(await added.result).toMatchObject({ state: "failed", exitCode: 1, error: { code: "wait_children_action_required" } });
    expect(added.read).toHaveBeenCalledTimes(2);
  });

  it("starts from an earlier result's cursor, so a child that settled between two waits is not missed", async () => {
    const first = await waitOnReported("any", [[finished("a", "5"), working("b", "2")]]).result;
    const { cursor } = first.observation;

    const missed = waitOnReported(["next", "--after", cursor], [[finished("a", "5"), finished("b", "3")]]);
    const report = await missed.result;
    expect(report).toMatchObject({ state: "completed", exitCode: 0 });
    expect(missed.read).toHaveBeenCalledTimes(1);
    expect(report.observation.cursor).not.toBe(cursor);

    const unchanged = waitOnReported(["next", "--after", cursor], [[finished("a", "5"), working("b", "2")]]);
    expect(await unchanged.result).toMatchObject({ state: "unknown", exitCode: 124 });
  });

  it("tells a second question or approval in one turn by the backend's outcome ID", async () => {
    const approval = (outcomeId) => reported("a", { state: "approval_required", turnCompletedCount: "5" }, { outcomeId });
    const first = await waitOnReported("any", [[approval("1".repeat(32))]]).result;
    expect(first).toMatchObject({ state: "failed", exitCode: 1 });
    expect(first.observation.children[0]).toMatchObject({ outcomeId: "1".repeat(32) });

    // The lead answered; the child asked again before the next wait started.
    const again = waitOnReported(["next", "--after", first.observation.cursor], [[approval("2".repeat(32))]]);
    expect(await again.result).toMatchObject({ state: "failed", exitCode: 1, error: { code: "wait_children_action_required" } });
    expect(again.read).toHaveBeenCalledTimes(1);

    const same = waitOnReported(["next", "--after", first.observation.cursor], [[approval("1".repeat(32))]]);
    expect(await same.result).toMatchObject({ state: "unknown", exitCode: 124 });
  });

  it("does not count a child that comes back to an outcome it already reported", async () => {
    const turn = reported("a", { state: "turn_completed", turnCompletedCount: "3" }, { outcomeId: "3".repeat(32) });
    const dialog = reported("a", { state: "dialog_open", turnCompletedCount: "3" }, { outcomeId: "d".repeat(32) });
    const busy = reported("a", { state: "working", turnCompletedCount: "3" });
    const first = await waitOnReported("next", [[turn], [dialog]]).result;
    expect(first).toMatchObject({ state: "failed", exitCode: 1 });

    // The dialog closed and background work came and went: still turn 3.
    const after = waitOnReported(["next", "--after", first.observation.cursor], [[turn], [busy], [turn]]);
    expect(await after.result).toMatchObject({ state: "unknown", exitCode: 124 });
    expect(after.read.mock.calls.length).toBeGreaterThan(3);
  });

  it("reads an exit once, with or without its turn count", async () => {
    const { result } = waitOnReported("next", [
      [reported("a", { state: "exited", turnCompletedCount: "3" })],
      [reported("a", { state: "exited", turnCompletedCount: null })],
    ]);
    expect(await result).toMatchObject({ state: "unknown", exitCode: 124 });
  });

  it("keeps waiting on settled children and is unknown only when no child can be observed", async () => {
    const unobservable = reported("u", { state: "unobservable", turnCompletedCount: null });
    expect(await waitOnReported("next", [[finished("a", "5"), unobservable]]).result)
      .toMatchObject({ state: "unknown", exitCode: 124, error: { code: "wait_timeout" } });
    expect(await waitOnReported("next", [[unobservable]]).result)
      .toMatchObject({ state: "unknown", exitCode: 2, error: { code: "wait_children_unobservable" } });
  });

  it("reads a terminal child's next finished turn on a backend without agent_spawn.children.v1", async () => {
    const { result, querySession } = waitFor("next", [run("a")], {
      "session-a": [
        session({ activity: "waiting", turn_completed_count: "1" }),
        session({ activity: "waiting", turn_completed_count: "1" }),
        session({ activity: "waiting", turn_completed_count: "2" }),
      ],
    });
    expect(await result).toMatchObject({ state: "completed", exitCode: 0 });
    expect(querySession).toHaveBeenCalledTimes(3);
  });

  it("prints the next wait, which resumes from this result", async () => {
    const backendReports = backend({ capabilities: REPORTS });
    const resolveContext = (children) => async () => ({
      backend: backendReports, sessionBackend: null, environment: CALLER_ENV,
      readChildren: async () => ({ children }),
    });
    let text = "";
    expect(await runWaitCommand(["--children", "any", "--timeout", "5"], {
      resolveContext: resolveContext([finished("a", "5")]), output: (chunk) => { text += chunk; },
    })).toBe(0);
    const printed = text.match(/^next: dure wait (--children next --after c1\.[\w-]+)$/mu);
    expect(printed).not.toBeNull();

    let json = "";
    expect(await runWaitCommand([...printed[1].split(" "), "--timeout", "0", "--json"], {
      resolveContext: resolveContext([finished("a", "6")]), output: (chunk) => { json += chunk; },
    })).toBe(0);
    expect(JSON.parse(json)).toMatchObject({ state: "completed", target: { mode: "next" } });

    // A named parent is quoted, so it never becomes shell syntax.
    text = "";
    await runWaitCommand(["--children", "any", "lead $(one)", "--workspace", "workspace-lead", "--timeout", "5"], {
      resolveContext: resolveContext([finished("a", "5")]), output: (chunk) => { text += chunk; },
    });
    expect(text).toMatch(/^next: dure wait --children next --after c1\.[\w-]+ 'lead \$\(one\)' --workspace workspace-lead$/mu);
  });

  it("parses --after only as a cursor for next", () => {
    const cursor = cursorOf({ "spawn-a": ["~turn_completed/5/", "f".repeat(32)] });
    expect(parseWaitArguments(["--children", "next", "--after", cursor])).toMatchObject({
      subject: "children", childrenMode: "next",
      childrenAfter: new Map([["spawn-a", ["~turn_completed/5/", "f".repeat(32)]]]),
    });
    expect(parseWaitArguments(["--children", "next"])).toMatchObject({ childrenAfter: undefined });
    expect(() => parseWaitArguments(["--children", "any", "--after", cursor])).toThrow(/--after/);
    for (const malformed of ["", "spawn-a", "c1.", "c1.!!", cursorOf(["spawn-a"]), cursorOf({ "spawn-a": "x" }),
      cursorOf({ "spawn-a": [] }), cursorOf({ "spawn-a": [5] }), cursorOf({ "spawn-a": Array(5).fill("x") }), cursorOf({ "": ["x"] })]) {
      expect(() => parseWaitArguments(["--children", "next", "--after", malformed])).toThrow(/--after/);
    }
    expect(() => parseWaitArguments(["agent-a", "--after", cursor]))
      .toThrow("--after goes with dure wait --children next|any|all, not with dure wait AGENT.");
  });
});

describe("the children request", () => {
  const reporting = backend({ capabilities: REPORTS });
  const full = Array.from({ length: 64 }, (_, index) =>
    reported(`c${String(index).padStart(2, "0")}`, { state: "working", turnCompletedCount: "0" }));

  it("asks agent_spawn.children for one parent's Runs, page by page", async () => {
    const sent = [];
    const pages = [page(full, full.at(-1).operationId), page([run("d", { launchState: "applying" })])];
    const listed = await readChildren({
      backend: reporting, parent: PARENT, deadlineMs: 900,
      requestBackend: async (_profile, request, options) => {
        sent.push({ request, options });
        return { result: pages[sent.length - 1] };
      },
    });
    expect(listed.children.map((child) => child.name)).toEqual([...full.map((child) => child.name), "d"]);
    expect(sent.map(({ request }) => request.body)).toEqual([
      { schemaVersion: 1, parent: PARENT },
      { schemaVersion: 1, parent: PARENT, after: full.at(-1).operationId },
    ]);
    expect(sent[0].request).toMatchObject({
      operation: "agent_spawn.children", requiredCapabilities: [AGENT_SPAWN_CHILDREN_CAPABILITY],
    });
    expect(sent[0].options.deadlineMs).toBe(900);

    const chat = await readChildren({
      backend: reporting, parent: PARENT_AGENT,
      requestBackend: async (_profile, request) => {
        sent.push({ request });
        return { result: page([reported("e", { state: "working", turnCompletedSequence: null }, { parent: undefined, parentAgent: PARENT_AGENT })]) };
      },
    });
    expect(chat.children).toHaveLength(1);
    expect(sent.at(-1).request.body).toEqual({ schemaVersion: 1, parentAgent: PARENT_AGENT });
  });

  it.each(["any", "all", "next"])("reports the turn after a second send for --children %s", async (mode) => {
    const firstPrompt = { state: "let_go", reason: "write_failed" };
    const launchState = "prompt_delivery_uncertain";
    const child = (settlement) => reported("a", settlement, { launchState, firstPrompt });
    const prior = await waitOnReported("any", [[child(undefined)]]).result;
    const requestBackend = vi.fn().mockResolvedValueOnce({ result: page([child({ state: "working", turnCompletedCount: "0" })]) })
      .mockResolvedValue({ result: page([child({ state: "turn_completed", turnCompletedCount: "1" })]) });
    const { result } = waitOnReported(mode === "next" ? [mode, "--after", prior.observation.cursor] : mode, [], {
      runBackend: async () => backend({ capabilities: [...REPORTS, "agent_spawn.first_prompt.v1"] }),
      readChildren: (query) => readChildren({ ...query, requestBackend }),
    });
    expect(await result).toMatchObject({ state: "completed", observation: { children: [
      { launchState, firstPrompt, state: "turn_completed" },
    ] } });
    expect(requestBackend).toHaveBeenCalledTimes(2);
  });

  it.each(["let_go", "unknown"])("keeps unread and ended children distinct from a first prompt %s", async (state) => {
    const firstPrompt = state === "let_go" ? { state, reason: "write_failed" } : { state };
    const child = (settlement) => reported("a", settlement, { launchState: "prompt_delivery_uncertain", firstPrompt });
    for (const end of ["stopped", "exited"]) {
      const { result, read } = waitOnReported("all", [[child({ state: "unavailable", errorCode: "timeout" })],
        [child({ state: end, turnCompletedCount: null })]]);
      expect(await result).toMatchObject({ observation: { children: [{ state: "exited", firstPrompt }] } });
      expect(read).toHaveBeenCalledTimes(2);
    }
  });

  it("prints a child's first prompt loss beside its finished turn", async () => {
    const firstPrompt = { state: "let_go", reason: "person_prompt" };
    const readChildren = async () => ({ children: [reported("a", { state: "turn_completed" },
      { launchState: "prompt_delivery_uncertain", firstPrompt })] });
    const output = vi.fn();
    await runWaitCommand(["--children", "all"], { output, resolveContext: async () => ({
      backend: null, runBackend: async () => backend({ capabilities: REPORTS }), environment: CALLER_ENV, readChildren,
    }) });
    expect(output.mock.calls[0][0]).toContain("may belong to");
  });

  it("keeps the first prompt failure when the agent exited before taking it", async () => {
    const firstPrompt = { state: "let_go", reason: "agent_exited" };
    const child = reported("a", { state: "launch_failed", turnCompletedCount: null },
      { launchState: "prompt_delivery_uncertain", firstPrompt });
    expect(await waitOnReported("any", [[child]]).result).toMatchObject({
      state: "failed", observation: { children: [{ state: "launch_failed", firstPrompt }] },
    });
  });

  it("reports a sign-in while held and a finished turn after a resume", async () => {
    const child = (prompt, state) => reported("a", { state }, {
      launchState: "prompt_delivery_uncertain", firstPrompt: { state: prompt },
    });
    expect(await waitOnReported("all", [[child("held", "input_required")]]).result)
      .toMatchObject({ exitCode: 1, observation: { children: [{ state: "attention_required" }] } });
    expect(await waitOnReported("all", [[child("unknown", "turn_completed")]]).result)
      .toMatchObject({ exitCode: 0, observation: { children: [{ state: "turn_completed" }] } });
  });

  it("refuses a listing that names another parent or a malformed settlement", async () => {
    const answer = (runs) => readChildren({
      backend: reporting, parent: PARENT, requestBackend: async () => ({ result: page(runs) }),
    });
    for (const runs of [
      [reported("a", { state: "working" }, { parent: { ...PARENT, workspaceId: "workspace-other" } })],
      [run("a")],
      [reported("a", { state: "working" }, { launchState: "applying" })],
      [reported("a", { state: "finished" })],
      [reported("a", { state: "working", extra: true })],
      [reported("a", { state: "turn_completed", turnCompletedCount: "-1" })],
      [reported("a", { state: "unavailable" })],
      [reported("a", { state: "working", errorCode: "hmux_descriptor_timeout" })],
      [reported("a", { state: "turn_completed", turnCompletedCount: "1" }, { outcomeId: "not-an-outcome" })],
      [run("a", { launchState: "applying", outcomeId: "0".repeat(32) })],
    ]) {
      await expect(answer(runs)).rejects.toMatchObject({ code: "runs_response_invalid" });
    }
  });
});

it.each([
  [{ state: "let_go", reason: "write_failed" }, undefined, "failed", "launch_failed"],
  [{ state: "unknown" }, undefined, "unknown", "unobservable"],
  [{ state: "written" }, { state: "turn_completed", turnCompletedCount: "1" }, "completed", "turn_completed"],
])("a child with a held first prompt reaches %j", async (firstPrompt, settlement, state, childState) => {
  const launchState = "prompt_delivery_uncertain";
  const { result, read } = waitOnReported("all", [
    [run("a", { launchState, firstPrompt: { state: "held" } })],
    [run("a", { launchState, firstPrompt, settlement })],
  ]);
  expect(await result).toMatchObject({ state, observation: { children: [{ launchState, firstPrompt, state: childState }] } });
  expect(read).toHaveBeenCalledTimes(2);
});

it("keeps waiting for a resumed child after an unread start", async () => {
  const launchState = "prompt_delivery_uncertain";
  const firstPrompt = { state: "unknown" };
  const requestBackend = vi.fn()
    .mockResolvedValueOnce({ result: page([reported("a", { state: "unavailable", errorCode: "timeout" }, { launchState })]) })
    .mockResolvedValueOnce({ result: page([reported("a", { state: "working" }, { launchState, firstPrompt })]) })
    .mockResolvedValue({ result: page([reported("a", { state: "turn_completed" }, { launchState, firstPrompt })]) });
  const { result } = waitOnReported("all", [], {
    runBackend: async () => backend({ capabilities: [...REPORTS, "agent_spawn.first_prompt.v1"] }),
    readChildren: query => readChildren({ ...query, requestBackend }),
  });
  expect(await result).toMatchObject({ exitCode: 0, observation: { children: [{ state: "turn_completed", firstPrompt }] } });
  expect(requestBackend).toHaveBeenCalledTimes(3);
});

it("reports an exit before the second send finished a turn without a resend line", async () => {
  const firstPrompt = { state: "let_go", reason: "write_failed" };
  const child = reported("a", { state: "exited", turnCompletedCount: "0" },
    { launchState: "prompt_delivery_uncertain", firstPrompt });
  const output = vi.fn();
  await runWaitCommand(["--children", "all"], { output, resolveContext: async () => ({
    backend: null, runBackend: async () => backend({ capabilities: REPORTS }), environment: CALLER_ENV,
    readChildren: async () => ({ children: [child] }),
  }) });
  expect(output.mock.calls[0][0]).toContain("exited");
  expect(output.mock.calls[0][0]).toContain("couldn't type");
  expect(output.mock.calls[0][0]).not.toMatch(/send it again/i);
});
