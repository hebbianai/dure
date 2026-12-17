// `dure stop` (#2424): --keep ends the session and keeps the Agent; a plain
// stop still removes it in this release, unless that would lose something.
import { describe, expect, it, vi } from "vitest";
import { describeAgentStake } from "../cli/lib/agent-stake.mjs";
import { AGENT_STOP_HELP, collectAgentStop, formatAgentStopReport, parseAgentStopCommand, STOP_KEEPS_AGENT_FROM }
  from "../cli/lib/agent-stop-command.mjs";
import { BackendTransportError } from "../cli/lib/backend-transport.mjs";

const STAKE = "agent_runtime.stake.inspect.v1";
const run = { agentId: "agent-lead", operationId: "spawn-lead", name: "lead", providerId: "claude", workspaceId: "workspace-1",
  projectId: "dure", launchState: "succeeded", createdAtMs: 1, updatedAtMs: 1 };
const nothing = { schemaVersion: 1, manages: 0, goal: null, unreadMessages: 0 };

function fixture({ stake = nothing, capabilities = [STAKE], stop = { schemaVersion: 1, stopped: true }, runs = [run],
  agents = [] } = {}) {
  const app = [];
  const placed = [];
  const requestBackend = vi.fn(async (_profile, request) => {
    if (request.operation === "agent_spawn.list") return { result: { schemaVersion: 1, runs, nextCursor: null } };
    const answer = { [STAKE]: stake, "agent_runtime.stop": stop,
      "agent_runtime.projection.inspect": { schemaVersion: 1, state: "unmanaged", agentId: request.body.agentId } }[request.operation];
    if (answer instanceof Error) throw answer;
    if (!answer) throw new Error(`Unexpected operation: ${request.operation}`);
    return { result: answer };
  });
  const collect = (selector, options = {}) => collectAgentStop({ selector, registry: { state: "available", agents },
    appServer: { port: 4321, token: "t" }, requestBackend,
    requestApp: async (_url, init) => {
      app.push(JSON.parse(init.body));
      return new Response(JSON.stringify({ ok: true, agent: { id: run.agentId, name: run.name },
        dispatchStop: { status: "workspace_preserved", workspaceDisposition: "preserve" } }));
    },
    resolveBackend: async (placement) => {
      placed.push(placement);
      return { profile: { id: placement ?? "local", transport: { kind: "local" }, expected: { capabilities } } };
    }, ...options });
  return { collect, app, placed, requestBackend, operations: () => requestBackend.mock.calls.map(([, { operation }]) => operation) };
}

describe("dure stop --keep", () => {
  it("ends the session and keeps the Agent, without asking the app to remove anything", async () => {
    const f = fixture({ stake: { ...nothing, manages: 6, unreadMessages: 2 } });
    const report = await f.collect("lead", { keep: true });
    expect(report).toEqual({ apiVersion: "dure.agent-stop/v1", ok: true, kept: true, agent: { id: "agent-lead", name: "lead" } });
    expect(f.requestBackend.mock.calls.at(-1)[1]).toMatchObject({ operation: "agent_runtime.stop",
      body: { schemaVersion: 1, agentId: "agent-lead" } });
    expect(f.app).toEqual([]);
    expect(formatAgentStopReport(report, "lead")).toBe([
      "lead stopped. The Agent is kept, with its manager, children, goal and unread messages.",
      "Start it again: dure runs resume lead --confirm-restart",
      "Remove it: dure remove lead --yes"].join("\n"));
  });

  it("goes to the backend the app's list places the Agent on", async () => {
    const f = fixture({ agents: [{ id: "agent-lead", name: "lead", project: "app", sessionId: "session-1",
      runtimeBinding: { source: "ssh", hostId: "devbox" } }] });
    expect(await f.collect("lead", { keep: true })).toMatchObject({ ok: true });
    expect(f.placed).toEqual(["devbox"]);
  });

  it("reports a refused or invalid answer as a failure", async () => {
    const refused = fixture({ stop: new BackendTransportError("backend_transport_remote_error",
      { details: { code: "agent_runtime_source_retained" } }) });
    expect(await refused.collect("lead", { keep: true })).toMatchObject({ ok: false, agent: { id: "agent-lead" },
      error: { remoteCode: "agent_runtime_source_retained" } });
    expect(await fixture({ stop: { schemaVersion: 1, stopped: false } }).collect("lead", { keep: true }))
      .toMatchObject({ ok: false, error: { code: "agent_stop_response_invalid" } });
    expect(await fixture({ runs: [] }).collect("ghost", { keep: true })).toMatchObject({ ok: false, error: { code: "run_not_found" } });
  });
});

describe("a plain dure stop", () => {
  it("removes an Agent that would lose nothing, and says what changes", async () => {
    const f = fixture();
    const report = await f.collect("lead");
    expect(report).toMatchObject({ ok: true, dispatchStop: { status: "workspace_preserved" },
      notice: { code: "agent_stop_will_keep_agent", release: STOP_KEEPS_AGENT_FROM } });
    expect(report).not.toHaveProperty("stakeUnknown");
    expect(f.app).toEqual([{ name: "lead", confirm: true }]);
    expect(formatAgentStopReport(report, "lead").split("\n")).toEqual([
      "lead stopped and removed (workspace_preserved); workspace preserved",
      `From Dure ${STOP_KEEPS_AGENT_FROM} on, dure stop keeps the Agent and ends only its session. ` +
        "Use dure remove to remove an Agent, or dure stop --keep to keep it now."]);
  });

  it.each([
    [{ manages: 6, unreadMessages: 2 }, "manages 6 agents and has 2 unread messages"],
    [{ manages: 1 }, "manages 1 agent"],
    [{ goal: "paused", unreadMessages: 1 }, "has an open goal (paused) and 1 unread message"],
    [{ goal: "active" }, "has an open goal"],
  ])("refuses one that would lose something (%j), and names both commands", async (stake, words) => {
    const f = fixture({ stake: { ...nothing, ...stake } });
    const report = await f.collect("lead");
    expect(report).toMatchObject({ ok: false, error: { code: "agent_stop_would_lose" }, agent: { id: "agent-lead" } });
    expect(formatAgentStopReport(report, "lead").split("\n")).toEqual([
      `agent_stop_would_lose: lead ${words}. Removing it would lose that, so nothing was stopped.`,
      "End only its session and keep it: dure stop lead --keep",
      "Remove it anyway: dure remove lead --yes"]);
    expect(f.app).toEqual([]);
    expect(f.operations()).not.toContain("dispatch.stop.preview");
  });

  it("is not stopped by a goal that ended", () => {
    expect(describeAgentStake({ ...nothing, goal: "complete" })).toBeNull();
    expect(describeAgentStake({ ...nothing, goal: "failed" })).toBeNull();
  });

  it.each([
    ["a failed read", { stake: new BackendTransportError("backend_transport_unavailable") }],
    ["an answer it can't read", { stake: { schemaVersion: 1, manages: "many" } }],
  ])("refuses when it can't check because of %s", async (_case, options) => {
    const f = fixture(options);
    const report = await f.collect("lead");
    expect(report).toMatchObject({ ok: false, error: { code: "agent_stop_unchecked" } });
    expect(formatAgentStopReport(report, "lead")).toContain("Remove it anyway: dure remove lead --yes");
    expect(f.app).toEqual([]);
  });

  it("refuses when its backend can't be reached", async () => {
    const f = fixture();
    const report = await f.collect("lead", { resolveBackend: async () => { throw new BackendTransportError("backend_transport_unavailable"); } });
    expect(report).toMatchObject({ ok: false, error: { code: "agent_stop_unchecked", cause: "backend_transport_unavailable" } });
    expect(f.app).toEqual([]);
  });

  it("removes on a backend older than the check, and says that it couldn't check", async () => {
    const f = fixture({ capabilities: [] });
    const report = await f.collect("lead");
    expect(report).toMatchObject({ ok: true, stakeUnknown: true });
    expect(formatAgentStopReport(report, "lead")).toContain("This backend is too old to say whether the Agent managed others");
  });

  it("leaves an Agent no backend knows to the app, which may still list it", async () => {
    const f = fixture({ runs: [], agents: [{ id: "agent-old", name: "old-agent", project: "app", sessionId: "session-old" }] });
    expect(await f.collect("app/old-agent")).toMatchObject({ ok: true });
    expect(f.app).toEqual([{ name: "app/old-agent", confirm: true }]);
  });
});

it("takes --keep only for stop, once", () => {
  expect(parseAgentStopCommand(["lead", "--keep", "--json"])).toEqual({ rest: ["stop", "lead"], keep: true, json: true });
  expect(() => parseAgentStopCommand(["lead", "--keep", "--keep"])).toThrow("Usage:");
  expect(AGENT_STOP_HELP).toContain(`From Dure\n${STOP_KEEPS_AGENT_FROM} on, it keeps the Agent.`);
});
