import { describe, expect, it, vi } from "vitest";
import { CLIENT_OUTBOX_CAPABILITY, CLIENT_OUTBOX_RECIPIENT_BEGINNING_CAPABILITY } from "../cli/lib/client-outbox-send.mjs";
import { spawnParentRequestFields } from "../cli/lib/contracts/spawn-parent.mjs";
import { CLIENT_LINK_CAPABILITY } from "../cli/lib/profile-messages-command.mjs";
import { collectAgentRun } from "../cli/lib/agent-run.mjs";
import { answerRoute, identifyCaller, introduceCaller, messagesFromBackend, recordRunParent } from "../cli/lib/client-introduction.mjs";
import { resolveRunParentAcrossBackends } from "../cli/lib/run-parent.mjs";
import { canonicalNativeReceipt, request, succeededNativeReceipt } from "./fixtures/agent-spawn-receipts.mjs";
import { refusal, runOf, sendBackend } from "./fixtures/send-backend.mjs";

// A Run started on a remote backend by an agent of this computer records
// that agent as its parent there, introduced through this computer's own
// backend (#1799).
const SESSION = { sessionId: "session-lead", workspaceId: "workspace-lead" };
const CALLER_ENV = { HMUX_SESSION_ID: SESSION.sessionId, HMUX_WORKSPACE_ID: SESSION.workspaceId };
const CLIENT = { clientId: "computer-0123456789", agentId: "agent-coordinator" };

function backend({ kind = "ssh", capabilities = [CLIENT_OUTBOX_CAPABILITY] } = {}) {
  return {
    profile: {
      id: kind === "local" ? "local" : "remote-a",
      transport: kind === "local" ? { kind: "local" } : { kind: "ssh", host: "dev.example.test", port: 22, user: "dev" },
      expected: { capabilities: ["agent_spawn.preview.v2", ...capabilities] },
    },
    transportOptions: {},
  };
}

describe("a Run on a remote backend records the agent of this computer that started it", () => {
  it("names the calling agent as this computer's backend knows it, recording nothing yet", async () => {
    const identify = vi.fn(async () => CLIENT);
    await expect(resolveRunParentAcrossBackends({ environment: CALLER_ENV, backend: backend() }, { identify }))
      .resolves.toEqual({ parent: CLIENT, source: "caller_client" });
    expect(identify).toHaveBeenCalledWith({ caller: { session: SESSION } });
    expect(spawnParentRequestFields(CLIENT, true)).toEqual({ parentClient: CLIENT });
  });

  it("names nobody outside an agent, with --no-parent, on the local backend, or for a backend without the outbox", async () => {
    const identify = vi.fn(async () => CLIENT);
    for (const [options, expected] of [
      [{ environment: {}, backend: backend() }, { parent: undefined, source: "none" }],
      [{ environment: CALLER_ENV, noParent: true, backend: backend() }, { parent: undefined, source: "none" }],
      [{ environment: CALLER_ENV, backend: backend({ capabilities: [] }) }, { parent: undefined, source: "none" }],
    ]) {
      await expect(resolveRunParentAcrossBackends(options, { identify })).resolves.toEqual(expected);
    }
    const local = await resolveRunParentAcrossBackends(
      { environment: CALLER_ENV, backend: backend({ kind: "local", capabilities: ["agent_spawn.parent_link.v1"] }) },
      { identify },
    );
    expect(local).toEqual({ parent: { session: SESSION }, source: "caller_session" });
    expect(identify).not.toHaveBeenCalled();
  });

  it("records no parent when this computer's backend can't name the agent", async () => {
    await expect(resolveRunParentAcrossBackends(
      { environment: CALLER_ENV, backend: backend() },
      { identify: async () => undefined },
    )).resolves.toEqual({ parent: undefined, source: "none" });
  });

  it("recognizes an unlisted terminal agent on this computer when a server has no outbox", async () => {
    const local = backend({ kind: "local", capabilities: ["agent_runtime.native_session.resolve.v1"] });
    const requestBackend = vi.fn(async () => ({ result: {
      schemaVersion: 1, ...SESSION, complete: true,
      agents: [{ agentId: CLIENT.agentId, workspaceId: SESSION.workspaceId, bindingGeneration: 1 }],
    } }));
    const resolved = await resolveRunParentAcrossBackends(
      { environment: CALLER_ENV, backend: backend({ capabilities: [] }) },
      { callerBackend: async () => local, requestBackend },
    );
    expect(resolved).toEqual({ parent: undefined, source: "unlinked_agent" });
    expect(requestBackend).toHaveBeenCalledWith(local.profile, expect.objectContaining({
      operation: "agent_runtime.native_session.resolve.v1", body: { schemaVersion: 1, ...SESSION },
    }), expect.anything());
  });

  it("asks about a moved agent's exact session even when the server has no outbox", async () => {
    const local = backend({ kind: "local", capabilities: [CLIENT_LINK_CAPABILITY, "agent_runtime.native_session.resolve.v1"] });
    const requestBackend = vi.fn(async (_profile, { operation }) => ({ result: operation === "client_link.client"
      ? { schemaVersion: 1, ...CLIENT }
      : { schemaVersion: 1, ...SESSION, complete: true, agents: [] } }));
    const resolved = await resolveRunParentAcrossBackends(
      { environment: CALLER_ENV, backend: backend({ capabilities: ["agent_spawn.started_by_agent.v1"] }) },
      { callerBackend: async () => local, requestBackend },
    );
    expect(resolved).toEqual({ parent: undefined, source: "unlinked_agent", startedByAgent: true });
    expect(requestBackend).toHaveBeenCalledExactlyOnceWith(local.profile, expect.objectContaining({
      operation: "client_link.client", body: { schemaVersion: 1, agent: { session: SESSION } },
    }), expect.anything());
  });

  it.each([
    ["the session has no unique agent", "client_link_agent_unknown", { source: "none" }],
    ["the lookup is unavailable", "client_link_store_failed", { source: "unlinked_agent", startedByAgent: true }],
  ])("uses a listed binding only as a fallback when %s", async (_reason, code, expected) => {
    const local = backend({ kind: "local", capabilities: [CLIENT_LINK_CAPABILITY] });
    const requestBackend = vi.fn(async () => { throw Object.assign(new Error("refused"), { details: { code } }); });
    const registry = { state: "available", agents: [
      { id: CLIENT.agentId, runtimeBinding: { source: "local", hostId: "local", ...SESSION } },
    ] };
    const resolved = await resolveRunParentAcrossBackends(
      { environment: CALLER_ENV, registry, backend: backend({ capabilities: ["agent_spawn.started_by_agent.v1"] }) },
      { callerBackend: async () => local, requestBackend },
    );
    expect(resolved).toEqual({ parent: undefined, ...expected });
    expect(requestBackend).toHaveBeenCalledTimes(1);
  });
});

describe("dure run warns the caller before starting a worker it cannot hear from", () => {
  const chat = { DURE_AGENT_ID: CLIENT.agentId, ...CALLER_ENV };
  const terminal = { id: CLIENT.agentId, runtimeBinding: { source: "local", hostId: "local", ...SESSION } };
  const origin = "agent_spawn.started_by_agent.v1";

  it.each([
    ["a store error", [CLIENT_LINK_CAPABILITY, "agent_spawn.list"], {
      "client_link.client": refusal("client_link_store_failed"),
      "agent_spawn.list": refusal("agent_spawn_store_failed"),
    }],
    ["an older backend with no Run record", ["agent_spawn.list"], {}],
    ["no local answer", [], {}],
  ])("keeps a local Chat parent without claiming origin after %s", async (_why, capabilities, answers) => {
    const local = sendBackend({ capabilities, answers });
    const options = { environment: chat, backend: backend({ kind: "local",
      capabilities: [origin, "agent_spawn.parent_claim.v1"] }) };
    const first = await resolveRunParentAcrossBackends(options, {
      callerBackend: async () => capabilities.length ? local.backend : null, requestBackend: local.requestBackend,
    });
    expect(first).toEqual({ parent: { agentId: CLIENT.agentId }, source: "caller_agent" });
    const recovered = sendBackend({ capabilities: [CLIENT_LINK_CAPABILITY], answers: { "client_link.client": CLIENT } });
    const retry = await resolveRunParentAcrossBackends(options, {
      callerBackend: async () => recovered.backend, requestBackend: recovered.requestBackend,
    });
    expect(retry).toEqual({ ...first, startedByAgent: true });
  });

  it("keeps the local Chat claim when discovering the caller backend exceeds the deadline", async () => {
    const local = backend({ kind: "local", capabilities: [origin, "agent_spawn.parent_claim.v1", CLIENT_LINK_CAPABILITY] });
    vi.useFakeTimers();
    try {
      const requestBackend = vi.fn(async () => ({ result: CLIENT }));
      const callerBackend = () => new Promise((resolve) => setTimeout(() => resolve(local), 200));
      const start = resolveRunParentAcrossBackends({ environment: chat, backend: local, deadlineMs: 100 },
        { callerBackend, requestBackend }).then((answer) => ({ answer, finished: Date.now() }));
      const started = Date.now();
      await vi.advanceTimersByTimeAsync(200);
      expect(await start).toEqual({ finished: started + 100,
        answer: { parent: { agentId: CLIENT.agentId }, source: "caller_agent" } });
      expect(requestBackend).not.toHaveBeenCalled();
    } finally {
      vi.useRealTimers();
    }
  });

  it.each([[undefined, true], [5000, false]])(
    "waits for a slow backend of this computer to name the return address on a server, within deadline %s",
    async (deadlineMs, named) => {
      const local = backend({ kind: "local", capabilities: [CLIENT_LINK_CAPABILITY, "agent_spawn.list"] });
      vi.useFakeTimers();
      try {
        const started = Date.now();
        const slow = (answer) => new Promise((resolve) => setTimeout(() => resolve(answer), 10_000));
        const callerBackend = () => slow(local);
        const requestBackend = vi.fn(async () => ({ result: CLIENT }));
        const start = resolveRunParentAcrossBackends({ environment: chat, backend: backend({ capabilities: [
          origin, CLIENT_OUTBOX_CAPABILITY] }), deadlineMs }, { callerBackend, requestBackend })
          .then((answer) => ({ answer, took: Date.now() - started }));
        await vi.advanceTimersByTimeAsync(10_000);
        expect(await start).toEqual(named
          ? { took: 10_000, answer: { parent: CLIENT, source: "caller_client", startedByAgent: true } }
          : { took: 5000, answer: { parent: undefined, source: "none" } });
      } finally {
        vi.useRealTimers();
      }
    });

  it("spends only the remaining command budget checking the local Chat Run after a store error", async () => {
    const local = backend({ kind: "local", capabilities: [origin, "agent_spawn.parent_claim.v1",
      CLIENT_LINK_CAPABILITY, "agent_spawn.list"] });
    vi.useFakeTimers();
    try {
      const reads = [];
      const callerBackend = async () => { vi.advanceTimersByTime(10); return local; };
      const requestBackend = async (_profile, { operation }, { deadlineMs }) => {
        reads.push([operation, deadlineMs]);
        if (operation === "client_link.client") {
          vi.advanceTimersByTime(60);
          throw refusal("client_link_store_failed");
        }
        return { result: { schemaVersion: 1, nextCursor: null, runs: [runOf({ agentId: CLIENT.agentId, name: "lead" })] } };
      };
      const resolved = await resolveRunParentAcrossBackends({ environment: chat, backend: local, deadlineMs: 100 },
        { callerBackend, requestBackend });
      expect(reads).toEqual([["client_link.client", 90], ["agent_spawn.list", 30]]);
      expect(resolved).toEqual({ parent: { agentId: CLIENT.agentId }, source: "caller_agent", startedByAgent: true });
    } finally {
      vi.useRealTimers();
    }
  });

  it.each([[undefined, 2500], [100, 100]])(
    "shares the caller lookup budget across a local Chat start with deadline %s", async (deadlineMs, limit) => {
      const local = backend({ kind: "local", capabilities: [origin, "agent_spawn.parent_claim.v1",
        CLIENT_LINK_CAPABILITY, "agent_spawn.list"] });
      vi.useFakeTimers();
      try {
        const started = Date.now();
        const requestBackend = vi.fn(async (_profile, _request, options) => {
          vi.advanceTimersByTime(options.deadlineMs);
          throw Object.assign(new Error("timeout"), { code: "backend_transport_timeout" });
        });
        const resolved = await resolveRunParentAcrossBackends({ environment: chat, backend: local, deadlineMs },
          { callerBackend: async () => local, requestBackend });
        expect(Date.now() - started).toBeLessThanOrEqual(limit);
        expect(requestBackend).toHaveBeenCalledTimes(1);
        expect(resolved).toEqual({ parent: { agentId: CLIENT.agentId }, source: "caller_agent" });
      } finally {
        vi.useRealTimers();
      }
    });

  it.each([
    ["with an outbox", {}, [CLIENT_OUTBOX_CAPABILITY]],
    ["without an outbox", {}, []],
    ["with --no-parent", { noParent: true }, [CLIENT_OUTBOX_CAPABILITY]],
    ["on this computer", { kind: "local" }, ["agent_spawn.parent_claim.v1"]],
  ])("never silences a person for a rejected inherited Chat ID %s", async (_why, options, capabilities) => {
    const local = backend({ kind: "local", capabilities: [CLIENT_LINK_CAPABILITY] });
    const requestBackend = vi.fn(async () => {
      throw Object.assign(new Error("refused"), { details: { code: "client_link_agent_unknown" } });
    });
    const identify = vi.fn(async () => null);
    const resolved = await resolveRunParentAcrossBackends({
      environment: chat, registry: { state: "available", agents: [terminal] }, noParent: options.noParent,
      backend: backend({ kind: options.kind, capabilities: [origin, ...capabilities] }),
    }, { callerBackend: async () => local, requestBackend, identify });
    expect(resolved).toEqual({ parent: undefined, source: "none" });
    expect(identify.mock.calls.length + requestBackend.mock.calls.length).toBe(1);
  });

  it("does not take an inherited Chat ID or a cached name for proof when the backend is unavailable", async () => {
    const resolved = await resolveRunParentAcrossBackends({
      environment: chat, noParent: true, backend: backend({ capabilities: [origin] }),
      registry: { state: "available", agents: [terminal] },
    }, { callerBackend: async () => null });
    expect(resolved).toEqual({ parent: undefined, source: "none" });
  });

  it("never confirms a Chat ID just because it matches a Run name on an older backend", async () => {
    const local = sendBackend({ capabilities: ["agent_spawn.list"],
      runs: [runOf({ agentId: "another-agent", name: CLIENT.agentId })] });
    const resolved = await resolveRunParentAcrossBackends({
      environment: chat, backend: backend({ capabilities: [origin] }),
    }, { callerBackend: async () => local.backend, requestBackend: local.requestBackend });
    expect(resolved).toEqual({ parent: undefined, source: "none" });
    expect(local.operations()).toEqual(["agent_spawn.list"]);
  });

  async function start({ environment = chat, agents = [], noParent, client = CLIENT, recorded = CLIENT, plannedClient,
    messages = true, kind, selector, workspaceId, capabilities = [CLIENT_OUTBOX_CAPABILITY] } = {}) {
    const target = backend({ kind, capabilities: ["agent_spawn.start.v1", ...capabilities] });
    const identify = vi.fn(async () => client ?? undefined);
    // This computer still records the Chat Run when a client lookup fails.
    const local = sendBackend({ capabilities: ["agent_spawn.list"],
      runs: [runOf({ agentId: CLIENT.agentId, name: "lead" })] });
    const { parent, source, startedByAgent } = await resolveRunParentAcrossBackends({
      environment, backend: target, registry: { state: "available", agents }, noParent, selector, workspaceId,
    }, { identify, callerBackend: async () => environment.DURE_AGENT_ID ? local.backend : null,
      requestBackend: local.requestBackend });
    const order = [];
    const bodies = [];
    const required = [];
    const requestBackend = async (_profile, { operation, body, requiredCapabilities }) => {
      expect(operation).toBe("agent_spawn.start");
      required.push(requiredCapabilities);
      order.push(body.prepareOnly ? "prepare" : "start");
      bodies.push(body);
      const receipt = body.prepareOnly ? canonicalNativeReceipt() : succeededNativeReceipt();
      receipt.plan.request.agentNameSupplied = true;
      const saved = plannedClient === undefined ? body.parentClient : plannedClient;
      if (saved) receipt.plan.request.parentClient = saved;
      if (body.parent) receipt.plan.request.parent = body.parent;
      return {
        backend: { id: "fixture", generation: "fixture-1", protocol: { major: 1, minor: 0 },
          capabilities: target.profile.expected.capabilities, observedAtMs: Date.now() },
        result: { schemaVersion: 1, receipt, place: { kind: "project", path: "/repo/dure" },
          conversation: body.prepareOnly || saved || body.startedByAgent ? null : { conversation: "personal-start", seq: 1 } },
      };
    };
    const recordRun = vi.fn(async () => recorded);
    const introduce = vi.fn(async () => CLIENT);
    const { report } = await collectAgentRun({
      ...request(), newAgent: true, agentNameSupplied: true, prompt: "never serialize this prompt",
      backend: target, requestBackend, parent, parentSource: source, startedByAgent, warn: (line) => order.push(line),
      recordRun, messagesFrom: async () => messages, introduce,
    });
    expect(report.receipt?.state, JSON.stringify(report.error)).toBe("succeeded");
    return { bodies, order, report, identify, required, recordRun, introduce };
  }

  it.each([
    ["a Chat agent with a client", {}],
    ["a remote start without a link", { client: null }],
    ["--no-parent inside Chat", { noParent: true }],
    ["--no-parent inside a terminal agent", { environment: CALLER_ENV, agents: [terminal], noParent: true }],
    ["a local terminal agent", { environment: CALLER_ENV, agents: [terminal], kind: "local" }],
    ["an agent naming another parent", { selector: "agent-coordinator", agents: [terminal], kind: "local" }],
  ])("marks both requests independently of the parent for %s", async (_why, options) => {
    const { bodies, required, report } = await start({ ...options,
      capabilities: [origin, CLIENT_OUTBOX_CAPABILITY, "agent_spawn.parent_link.v1"] });
    expect(bodies.map((body) => body.startedByAgent)).toEqual([true, true]);
    for (const caps of required) expect(caps).toContain(origin);
    expect(report.receipt.plan.request).not.toHaveProperty("startedByAgent");
    if (options.noParent || options.client === null) {
      for (const body of bodies) expect(body.parentClient ?? body.parent ?? body.parentClaim ?? body.parentAgent).toBeUndefined();
    }
  });

  it.each([
    ["an older backend", { capabilities: [CLIENT_OUTBOX_CAPABILITY] }],
    ["a person's own terminal", { kind: "local", environment: CALLER_ENV }],
    ["a person's unattended script", { environment: {} }],
    ["a person naming a parent", { kind: "local", environment: {}, selector: terminal.id, agents: [terminal] }],
  ])("omits the origin and capability for %s", async (_why, options) => {
    const { bodies, required } = await start({ capabilities: [origin, "agent_spawn.parent_link.v1"], ...options });
    for (const body of bodies) expect(body).not.toHaveProperty("startedByAgent");
    for (const caps of required) expect(caps).not.toContain(origin);
  });

  it("sends the Chat agent through both starts, ahead of the runtime Session", async () => {
    const { order, bodies, identify, report } = await start();
    expect(identify).toHaveBeenCalledWith({ caller: { agentId: CLIENT.agentId } });
    expect(bodies.map((body) => body.parentClient)).toEqual([CLIENT, CLIENT]);
    expect(report.receipt.plan.request.parentClient).toEqual(CLIENT);
    expect(order).toEqual(["prepare", "start"]);
  });

  it.each([
    ["fails", null, CLIENT],
    ["recovers", CLIENT, null],
  ])("keeps the recorded plan without introducing a client when the lookup %s on retry", async (_why, client, plannedClient) => {
    const { report, order, recordRun, introduce } = await start({ client, plannedClient });
    expect(report.receipt.plan.request.parentClient).toEqual(plannedClient ?? undefined);
    expect(recordRun).not.toHaveBeenCalled();
    expect(introduce).not.toHaveBeenCalled();
    expect(order).toEqual(["prepare", expect.stringContaining("dure wait"), "start"]);
  });

  it("does not warn about an intentionally omitted parent", async () => {
    const { bodies, order, report } = await start({ noParent: true, capabilities: [origin, CLIENT_OUTBOX_CAPABILITY] });
    for (const body of bodies) expect(body.parentClient ?? body.parentAgent ?? body.parentClaim ?? body.parent).toBeUndefined();
    expect(order).toEqual(["prepare", "start"]);
    expect(report.hostWarnings).toBeUndefined();
  });

  it.each([
    ["messages are off", { messages: false }, CLIENT],
    ["recording failed", { recorded: null }, CLIENT],
    ["the client changed", { recorded: { ...CLIENT, clientId: "computer-9876543210" } }, CLIENT],
    ["the local backend knows the Chat Run but has no client", { client: null }],
    ["the terminal agent has no client", { environment: CALLER_ENV, agents: [terminal], client: null }],
    ["the server has no outbox", { capabilities: [] }],
  ])("keeps only a real client and gives a way to follow the worker when %s", async (_why, options, expected) => {
    const { bodies, order, report } = await start(options);
    for (const body of bodies) {
      expect(body.parentClient).toEqual(expected);
      expect(body.parentAgent ?? body.parentClaim ?? body.parent).toBeUndefined();
    }
    const follow = `\`dure wait ${report.receipt.plan.agentId} --backend remote-a\``;
    const message = options.messages === false
      ? `Ask the person here to run \`dure profiles messages remote-a on\` to receive results, or follow the worker with ${follow}.`
      : `Results can't reach you automatically, so follow the worker with ${follow}.`;
    expect(order).toEqual(["prepare", message + "\n", "start"]);
    expect(report.hostWarnings).toContainEqual(expect.objectContaining({ message }));
  });

  it("never takes an unattended shell, another workspace or another host for an agent", async () => {
    for (const options of [{ environment: {} }, { environment: CALLER_ENV },
      { environment: { ...CALLER_ENV, HMUX_WORKSPACE_ID: "other" }, agents: [terminal] },
      { environment: CALLER_ENV, agents: [{ ...terminal, runtimeBinding: { ...SESSION, source: "ssh" } }] }]) {
      expect((await start({ ...options, client: null })).order).toEqual(["prepare", "start"]);
    }
  });
});

describe("dure run introduces the agent only once the backend started the Run", () => {
  const PROMPT = "never serialize this prompt";

  function spawnBackend({ applyFails = false, plannedClient } = {}) {
    let preview;
    return vi.fn(async (_profile, envelope) => {
      if (envelope.operation === "agent_spawn.preview") {
        preview = canonicalNativeReceipt(envelope.body);
        if (plannedClient) preview.plan.request.parentClient = plannedClient;
      }
      if (envelope.operation === "agent_spawn.apply" && applyFails) {
        throw Object.assign(new Error("refused"), { code: "backend_transport_remote_error" });
      }
      const completed = succeededNativeReceipt();
      completed.plan = preview.plan;
      return {
        backend: { id: "fixture", generation: "fixture-1", protocol: { major: 1, minor: 0 },
          capabilities: ["agent_spawn.preview.v2", "agent_spawn.apply"], observedAtMs: Date.now() },
        result: { schemaVersion: 1, receipt: envelope.operation === "agent_spawn.preview" ? preview : completed },
      };
    });
  }

  const remote = { profile: { id: "remote-a", transport: { kind: "local" }, expected: { capabilities: [] } } };

  it("rejects a different recorded client before registering the Run", async () => {
    const recordRun = vi.fn();
    const introduce = vi.fn();
    const requestBackend = spawnBackend({ plannedClient: { ...CLIENT, agentId: "other-agent" } });
    const { report } = await collectAgentRun({ ...request(), prompt: PROMPT, backend: remote,
      requestBackend, parent: CLIENT, recordRun, introduce });
    expect(report.error.code).toBe("backend_agent_spawn_identity_mismatch");
    expect(recordRun).not.toHaveBeenCalled();
    expect(introduce).not.toHaveBeenCalled();
  });

  it("after a Run the backend started", async () => {
    const introduce = vi.fn(async () => CLIENT);
    const { report } = await collectAgentRun({ ...request(), prompt: PROMPT, backend: remote,
      requestBackend: spawnBackend(), parent: CLIENT, introduce, recordRun: async () => CLIENT });
    expect(report.receipt.state).toBe("succeeded");
    expect(introduce).toHaveBeenCalledWith({ profileId: "remote-a", caller: { agentId: CLIENT.agentId } });
  });

  it("warns when results can arrive but the parent introduction for messages was not confirmed", async () => {
    const warn = vi.fn();
    const { report } = await collectAgentRun({ ...request(), prompt: PROMPT, backend: remote,
      requestBackend: spawnBackend(), parent: CLIENT, introduce: async () => undefined, recordRun: async () => CLIENT, warn });
    expect(report.receipt.state).toBe("succeeded");
    expect(warn).toHaveBeenCalledWith(expect.stringContaining("dure send --to-client --parent may not reach you"));
    expect(warn).toHaveBeenCalledWith(expect.stringContaining(`dure runs response ${report.receipt.plan.agentId} --backend remote-a`));
  });

  it("never for a Run the backend didn't start, or one with another parent", async () => {
    const introduce = vi.fn(async () => CLIENT);
    const { report } = await collectAgentRun({ ...request(), prompt: PROMPT, backend: remote,
      requestBackend: spawnBackend({ applyFails: true }), parent: CLIENT, introduce, recordRun: async () => CLIENT });
    expect(report.receipt?.state).not.toBe("succeeded");
    await collectAgentRun({ ...request(), prompt: PROMPT, backend: remote, requestBackend: spawnBackend(), introduce });
    expect(introduce).not.toHaveBeenCalled();
  });
});

describe("dure run records the Run on this computer before it starts", () => {
  const PROMPT = "never serialize this prompt";
  const remote = { profile: { id: "remote-a", transport: { kind: "local" }, expected: { capabilities: [] } } };

  function orderedBackend(order) {
    let preview;
    return vi.fn(async (_profile, envelope) => {
      order.push(envelope.operation);
      if (envelope.operation === "agent_spawn.preview") preview = canonicalNativeReceipt(envelope.body);
      const completed = succeededNativeReceipt();
      completed.plan = preview.plan;
      return {
        backend: { id: "fixture", generation: "fixture-1", protocol: { major: 1, minor: 0 },
          capabilities: ["agent_spawn.preview.v2", "agent_spawn.apply"], observedAtMs: Date.now() },
        result: { schemaVersion: 1, receipt: envelope.operation === "agent_spawn.preview" ? preview : completed },
      };
    });
  }

  it("with the plan's operation and child, so the child's first result finds it", async () => {
    const order = [];
    const recordRun = vi.fn(async () => { order.push("record"); return CLIENT; });
    const warn = vi.fn();
    const { report, recordedLocalParent } = await collectAgentRun({ ...request(), prompt: PROMPT, backend: remote,
      requestBackend: orderedBackend(order), parent: CLIENT, introduce: async () => CLIENT, recordRun, warn });
    expect(report.receipt.state).toBe("succeeded");
    expect(recordedLocalParent).toEqual({ agentId: CLIENT.agentId });
    expect(order).toEqual(["agent_spawn.preview", "record", "agent_spawn.apply"]);
    expect(recordRun).toHaveBeenCalledWith({
      profileId: "remote-a",
      caller: { agentId: CLIENT.agentId },
      run: { operationId: report.receipt.operationId, agentId: report.receipt.plan.agentId },
    });
    expect(warn).not.toHaveBeenCalled();
  });

  it("starts it anyway when this computer's backend can't, and says its results won't come", async () => {
    const warn = vi.fn();
    const { report, recordedLocalParent } = await collectAgentRun({ ...request(), prompt: PROMPT, backend: remote,
      requestBackend: orderedBackend([]), parent: CLIENT, introduce: async () => CLIENT,
      recordRun: async () => undefined, warn });
    expect(report.receipt.state).toBe("succeeded");
    expect(recordedLocalParent).toBeUndefined();
    expect(warn).toHaveBeenCalledWith(
      `Results can't reach you automatically, so follow the worker with \`dure wait ${report.receipt.plan.agentId} --backend remote-a\`.\n`,
    );
    expect(report.hostWarnings[0].cause).toBe("unrecorded");
  });

  it("records nothing for a Run without a parent on this computer", async () => {
    const recordRun = vi.fn(async () => CLIENT);
    await collectAgentRun({ ...request(), prompt: PROMPT, backend: remote, requestBackend: orderedBackend([]),
      introduce: async () => CLIENT, recordRun });
    expect(recordRun).not.toHaveBeenCalled();
  });
});

describe("naming and introducing the calling agent through this computer's backend", () => {
  const local = (capabilities = [CLIENT_LINK_CAPABILITY]) => async () => ({
    profile: { id: "local", transport: { kind: "local" }, expected: { capabilities } },
    transportOptions: {},
  });

  it("asks this computer's backend and takes the computer and agent it answers", async () => {
    const request = vi.fn(async () => ({ result: { schemaVersion: 1, ...CLIENT } }));
    await expect(introduceCaller({ profileId: "remote-a", caller: { agentId: CLIENT.agentId } }, { backend: local(), request }))
      .resolves.toEqual(CLIENT);
    await expect(identifyCaller({ caller: { agentId: CLIENT.agentId } }, { backend: local(), request }))
      .resolves.toEqual(CLIENT);
    const run = { operationId: "operation-child-1", agentId: "agent-child-1" };
    await expect(recordRunParent({ profileId: "remote-a", caller: { agentId: CLIENT.agentId }, run },
      { backend: local(), request })).resolves.toEqual(CLIENT);
    expect(request.mock.calls.map((call) => call[1])).toEqual([
      {
        operation: "client_link.introduce",
        requiredCapabilities: [CLIENT_LINK_CAPABILITY],
        body: { schemaVersion: 1, profileId: "remote-a", agent: { agentId: CLIENT.agentId } },
      },
      {
        operation: "client_link.client",
        requiredCapabilities: [CLIENT_LINK_CAPABILITY],
        body: { schemaVersion: 1, agent: { agentId: CLIENT.agentId } },
      },
      {
        operation: "client_link.record_run",
        requiredCapabilities: [CLIENT_LINK_CAPABILITY],
        body: { schemaVersion: 1, profileId: "remote-a", agent: { agentId: CLIENT.agentId }, run },
      },
    ]);
  });

  it("gives nothing when that backend can't, refuses, or answers what it shouldn't", async () => {
    const caller = { profileId: "remote-a", caller: { agentId: CLIENT.agentId } };
    const request = vi.fn(async () => ({ result: CLIENT }));
    await expect(introduceCaller(caller, { backend: local([]), request })).resolves.toBeUndefined();
    await expect(introduceCaller(caller, { backend: async () => ({ error: new Error("down") }), request }))
      .resolves.toBeUndefined();
    expect(request).not.toHaveBeenCalled();
    await expect(introduceCaller(caller, { backend: local(), request: async () => { throw new Error("refused"); } }))
      .resolves.toBeUndefined();
    await expect(introduceCaller(caller, { backend: local(), request: async () => ({ result: { clientId: "NOT VALID", agentId: "a" } }) }))
      .resolves.toBeUndefined();
  });
});

describe("how an agent on a remote backend answers an agent of this computer (#2807)", () => {
  const local = (capabilities = [CLIENT_LINK_CAPABILITY]) => async () => ({
    profile: { id: "local", transport: { kind: "local" }, expected: { capabilities } },
    transportOptions: {},
  });
  const consent = (profileId, holds, rest = {}) => ({ consent: { profileId, scope: "introduced" }, holds, ...rest });
  const consents = (...entries) => vi.fn(async () => ({ result: { schemaVersion: 1, keyUsable: true, consents: entries } }));
  const ANSWER = "To answer it, run `dure send --to-client agent-coordinator --client computer-0123456789 <text>`.";

  it("reads whether messages from that backend are on from this computer's consents", async () => {
    const request = consents(consent("remote-a", true, { alsoFor: [] }));
    await expect(messagesFromBackend("remote-a", { backend: local(), request })).resolves.toBe(true);
    expect(request.mock.calls[0][1]).toEqual({ operation: "client_link.consents",
      requiredCapabilities: [CLIENT_LINK_CAPABILITY], body: { schemaVersion: 1 } });
    // Another profile of the same backend holds it on for this one too.
    await expect(messagesFromBackend("remote-a", { backend: local(),
      request: consents(consent("remote-b", true, { alsoFor: ["remote-a"] })) })).resolves.toBe(true);
  });

  it("says they are off with no consent for that backend, or one that no longer holds", async () => {
    for (const request of [consents(), consents(consent("remote-b", true, { alsoFor: [] })),
      consents(consent("remote-a", false, { lapsed: "moved" }))]) {
      await expect(messagesFromBackend("remote-a", { backend: local(), request })).resolves.toBe(false);
    }
  });

  it("can't say when this computer's backend can't, refuses, or answers what it shouldn't", async () => {
    const request = consents(consent("remote-a", true));
    await expect(messagesFromBackend("remote-a", { backend: local([]), request })).resolves.toBeUndefined();
    await expect(messagesFromBackend("remote-a", { backend: async () => ({ error: new Error("down") }), request }))
      .resolves.toBeUndefined();
    expect(request).not.toHaveBeenCalled();
    await expect(messagesFromBackend("remote-a", { backend: local(), request: async () => { throw new Error("refused"); } }))
      .resolves.toBeUndefined();
    await expect(messagesFromBackend("remote-a", { backend: local(), request: async () => ({ result: {} }) }))
      .resolves.toBeUndefined();
  });

  it("ends the message with the send that answers the sender, unless messages from there are off", async () => {
    const remoteA = backend();
    const on = vi.fn(async () => true);
    await expect(answerRoute(remoteA, CLIENT, { messagesFrom: on })).resolves.toEqual({ line: ANSWER });
    expect(on).toHaveBeenCalledWith("remote-a");
    await expect(answerRoute(remoteA, CLIENT, { messagesFrom: async () => undefined })).resolves.toEqual({ line: ANSWER });
    await expect(answerRoute(remoteA, CLIENT, { messagesFrom: async () => false })).resolves.toEqual({
      unsaid: "The message doesn't say how to answer it: messages from agents on remote-a are off on this computer, so " +
        "answers can't reach agent-coordinator until the person here runs dure profiles messages remote-a on." });
  });

  describe("short, as dure send 970661a0 <text>, only when both computers read the beginning of an Agent ID (#2924)", () => {
    const sender = { clientId: "computer-0123456789", agentId: "agent-970661a0c0ffee00c0ffee00c0ffee00" };
    const LONG = "To answer it, run `dure send --to-client agent-970661a0c0ffee00c0ffee00c0ffee00 " +
      "--client computer-0123456789 <text>`.";
    const BEGINNINGS = [CLIENT_OUTBOX_CAPABILITY, CLIENT_OUTBOX_RECIPIENT_BEGINNING_CAPABILITY];
    const newB = () => backend({ capabilities: BEGINNINGS });
    // This computer's backend as it serves this CLI now (local-backend-profile.mjs servedProfile).
    const serving = (capabilities) => vi.fn(async () => ({ profile: { id: "local", expected: { capabilities } } }));
    const on = async () => true;

    it("says the short line when the other computer's dure and this computer's backend both read one", async () => {
      await expect(answerRoute(newB(), sender, { messagesFrom: on, ownBackend: serving(BEGINNINGS) })).resolves.toEqual({
        line: "Answer: `dure send 970661a0 <text>`" });
    });

    it("keeps the long line for an older dure on the other computer, and doesn't ask this computer's backend", async () => {
      const ownBackend = serving(BEGINNINGS);
      await expect(answerRoute(backend(), sender, { messagesFrom: on, ownBackend })).resolves.toEqual({ line: LONG });
      expect(ownBackend).not.toHaveBeenCalled();
    });

    it("keeps the long line while this computer's backend is the release before this CLI's, or can't be read", async () => {
      for (const ownBackend of [serving([CLIENT_OUTBOX_CAPABILITY]), async () => ({ error: new Error("down") })]) {
        await expect(answerRoute(newB(), sender, { messagesFrom: on, ownBackend })).resolves.toEqual({ line: LONG });
      }
    });

    it("keeps the long line for an Agent ID that has no short form, or is of another kind", async () => {
      const ownBackend = serving(BEGINNINGS);
      await expect(answerRoute(newB(), CLIENT, { messagesFrom: on, ownBackend })).resolves.toEqual({ line: ANSWER });
      const other = { ...sender, agentId: "runtime-970661a0c0ffee00c0ffee00" };
      await expect(answerRoute(newB(), other, { messagesFrom: on, ownBackend })).resolves.toEqual({
        line: "To answer it, run `dure send --to-client runtime-970661a0c0ffee00c0ffee00 --client computer-0123456789 <text>`." });
    });

    it("says no line at all while messages from there are off", async () => {
      await expect(answerRoute(newB(), sender, { messagesFrom: async () => false, ownBackend: serving(BEGINNINGS) }))
        .resolves.toEqual({ unsaid: expect.stringContaining("messages from agents on remote-a are off") });
    });
  });

  it("has nothing to say without a sender this computer names, or one --to-client can't take", async () => {
    const messagesFrom = vi.fn(async () => true);
    await expect(answerRoute(backend(), undefined, { messagesFrom })).resolves.toEqual({});
    expect(messagesFrom).not.toHaveBeenCalled();
    for (const client of [{ ...CLIENT, agentId: "agent:with:colons" }, { ...CLIENT, agentId: `a${"b".repeat(64)}` },
      { ...CLIENT, clientId: "Computer-0123456789" }]) {
      await expect(answerRoute(backend(), client, { messagesFrom })).resolves.toEqual({});
    }
  });
});

// --parent SESSION --parent-workspace ID take them as dure ls shows them, by
// their beginnings, and a pair that fits several Sessions selects none (#2924).
describe("a parent Session typed by its beginnings", () => {
  const part = (head) => head.padEnd(32, "0");
  const lead = { sessionId: `session-${part("970661a0")}`, workspaceId: `workspace-${part("5e5e5e01")}` };
  const twin = { sessionId: `session-${part("970661ff")}`, workspaceId: lead.workspaceId };
  const census = (rows) => vi.fn(async (keep) => ({ kind: "dure.sessions.list", inventoryComplete: true, sessions: rows.filter(keep) }));
  const local = backend({ kind: "local", capabilities: ["agent_spawn.parent_link.v1"] });
  const parent = (selector, workspaceId, list) =>
    resolveRunParentAcrossBackends({ selector, workspaceId, environment: {}, backend: local }, { list });

  it("records the whole Session they select, and reads no census for whole IDs", async () => {
    expect(await parent("970661a0", "5e5e5e01", census([lead, twin]))).toEqual({ parent: { session: lead }, source: "explicit" });
    const list = census([lead]);
    expect(await parent(lead.sessionId, lead.workspaceId, list)).toEqual({ parent: { session: lead }, source: "explicit" });
    expect(list).not.toHaveBeenCalled();
  });

  it("refuses a pair that fits several Sessions, naming each whole", async () => {
    await expect(parent("970661", "5e5e5e01", census([lead, twin]))).rejects.toMatchObject({ code: "run_parent_invalid",
      message: expect.stringContaining(`2 Sessions match 970661 --workspace 5e5e5e01. Retry with one of them:\n  ${lead.sessionId}`) });
  });
});
