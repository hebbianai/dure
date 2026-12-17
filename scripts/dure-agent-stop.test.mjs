// `dure stop` (#2424): --keep ends the session and keeps the Agent; a plain
// stop still removes it until January 2027, unless that would lose something.
import { describe, expect, it, vi } from "vitest";
import { describeAgentStake } from "../cli/lib/agent-stake.mjs";
import { AGENT_STOP_HELP, collectAgentStop, formatAgentStopReport, parseAgentStopCommand }
  from "../cli/lib/agent-stop-command.mjs";
import { BackendTransportError } from "../cli/lib/backend-transport.mjs";

const STAKE = "agent_runtime.stake.inspect.v1";
const run = { agentId: "agent-lead", operationId: "spawn-lead", name: "lead", providerId: "claude", workspaceId: "workspace-1",
  projectId: "dure", launchState: "succeeded", createdAtMs: 1, updatedAtMs: 1 };
const nothing = { schemaVersion: 1, manages: 0, goal: null, unreadMessages: 0 };

/** An app that presents no Agent of its own unless told: it removes the one
 * a request names, by its exact ID or, as the app does, by its name. */
function fixture({ stake = nothing, capabilities = [STAKE], stop = { schemaVersion: 1, stopped: true }, runs = [run],
  agents = [], registryState = "available", observation = { state: "unmanaged" } } = {}) {
  const app = [];
  const placed = [];
  const requestBackend = vi.fn(async (_profile, request) => {
    if (request.operation === "agent_spawn.list") {
      const { selector } = request.body;
      return { result: { schemaVersion: 1, nextCursor: null, runs: runs.filter((one) => selector === undefined ||
        [one.name, one.agentId, one.operationId].includes(selector)) } };
    }
    const answer = { [STAKE]: stake, "agent_runtime.stop": stop,
      "agent_runtime.projection.inspect": { schemaVersion: 1, agentId: request.body.agentId, ...observation } }[request.operation];
    if (answer instanceof Error) throw answer;
    if (!answer) throw new Error(`Unexpected operation: ${request.operation}`);
    return { result: answer };
  });
  const collect = (selector, options = {}) => collectAgentStop({ selector, registry: { state: registryState, agents },
    appServer: { port: 4321, token: "t" }, requestBackend,
    requestApp: async (_url, init) => {
      app.push(JSON.parse(init.body));
      return new Response(JSON.stringify({ ok: true, agent: { id: run.agentId, name: run.name },
        dispatchStop: { status: "workspace_preserved", workspaceDisposition: "preserve" } }));
    },
    resolveBackend: async (placement) => {
      placed.push(placement);
      return { profile: { id: options.backendId ?? placement ?? "local", transport: { kind: "local" }, expected: { capabilities } } };
    }, ...options });
  return { collect, app, placed, requestBackend, operations: () => requestBackend.mock.calls.map(([, { operation }]) => operation) };
}

describe("dure stop --keep", () => {
  it("ends the session and keeps the Agent, without asking the app to remove anything", async () => {
    const f = fixture({ stake: { ...nothing, manages: 6, unreadMessages: 2 } });
    const report = await f.collect("lead", { keep: true });
    expect(report).toEqual({ apiVersion: "dure.agent-stop/v1", ok: true, kept: true, agent: { id: "agent-lead", name: "lead" },
      next: { resume: ["runs", "resume", "agent-lead", "--backend", "local", "--confirm-restart"],
        remove: ["remove", "agent-lead", "--backend", "local", "--yes"] } });
    expect(f.requestBackend.mock.calls.at(-1)[1]).toMatchObject({ operation: "agent_runtime.stop",
      body: { schemaVersion: 1, agentId: "agent-lead" } });
    expect(f.app).toEqual([]);
    expect(formatAgentStopReport(report, "lead")).toBe([
      "lead stopped. The Agent is kept, with its manager, children, goal and unread messages.",
      "Start it again: dure runs resume agent-lead --backend local --confirm-restart",
      "Remove it: dure remove agent-lead --backend local --yes"].join("\n"));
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
      notice: { code: "agent_stop_will_keep_agent", month: "2027-01" } });
    expect(report).not.toHaveProperty("stakeUnknown");
    // The Agent that was checked, by its exact ID.
    expect(f.app).toEqual([{ name: "agent-lead", confirm: true }]);
    expect(formatAgentStopReport(report, "lead").split("\n")).toEqual([
      "lead stopped and removed (workspace_preserved); workspace preserved",
      "From January 2027, dure stop keeps the Agent. Use dure remove to remove it."]);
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
      "End only its session and keep it: dure stop agent-lead --keep --backend local",
      "Remove it anyway: dure remove agent-lead --backend local --yes"]);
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
    expect(formatAgentStopReport(report, "lead")).toContain("Remove it anyway: dure remove agent-lead --backend local --yes");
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
    expect(f.app).toEqual([{ name: "agent-old", confirm: true }]);
  });
});

describe("dure stop acts on the one Agent it checked", () => {
  const listed = (id, hostId, name = "lead", more = {}) => ({ id, name, project: "app", sessionId: `session-${id}`,
    runtimeBinding: { source: hostId === "local" ? "local" : "ssh", hostId }, ...more });
  const modes = [["plain", {}], ["--keep", { keep: true }]];

  it.each(modes)("refuses a %s stop of an Agent the list places on another backend than --backend", async (_mode, mode) => {
    for (const selector of ["lead", "agent-lead"]) {
      const f = fixture({ agents: [listed("agent-lead", "devbox")], stake: { ...nothing, manages: 6 }, runs: [] });
      const report = await f.collect(selector, { ...mode, backendId: "local" });
      expect(report).toMatchObject({ ok: false, error: { code: "agent_on_other_backend" } });
      expect(report.error.message).toContain("--backend devbox");
      expect([f.app, f.operations()]).toEqual([[], []]);
    }
  });

  it.each(modes)("refuses a %s stop of a name that several listed Agents share, unless --backend or a pane says which", async (_mode, mode) => {
    const agents = [listed("agent-lead", "local"), listed("agent-other", "devbox")];
    const f = fixture({ agents });
    const report = await f.collect("lead", mode);
    expect(report).toMatchObject({ ok: false, error: { code: "run_selector_ambiguous", candidates: [
      { agentId: "agent-lead" }, { agentId: "agent-other" }] } });
    expect(report.error.candidates.map(({ retry }) => retry.join(" "))).toEqual(mode.keep
      ? ["stop agent-lead --keep --backend local", "stop agent-other --keep --backend devbox"]
      : ["stop agent-lead --backend local --yes", "stop agent-other --backend devbox --yes"]);
    expect([f.app, f.operations()]).toEqual([[], []]);
    expect(formatAgentStopReport(report, "lead")).toContain("dure stop agent-other");

    expect(await f.collect("lead", { ...mode, backendId: "local" })).toMatchObject({ ok: true, agent: { id: "agent-lead" } });
  });

  it.each(modes)("refuses a %s stop by name while the app's list can't be read in full", async (_mode, mode) => {
    for (const registryState of ["partial", "invalid"]) {
      const f = fixture({ registryState, agents: [] });
      expect(await f.collect("lead", mode)).toMatchObject({ ok: false, error: { code: "agent_list_incomplete" } });
      expect(f.app).toEqual([]);
      expect(f.operations()).not.toContain("agent_runtime.stop");
      expect(await f.collect("agent-lead", mode)).toMatchObject({ ok: true, agent: { id: "agent-lead" } });
    }
  });

  it("checks and removes the listed Agent, not a Run that once had its name", async () => {
    const f = fixture({ agents: [listed("agent-new", "local")], runs: [run, { ...run, agentId: "agent-new",
      operationId: "spawn-new", name: "first-name" }] });
    await f.collect("lead");
    expect(f.requestBackend.mock.calls.map(([, request]) => request).find(({ operation }) => operation === STAKE).body.agentId)
      .toBe("agent-new");
    expect(f.app).toEqual([{ name: "agent-new", confirm: true }]);
  });

  it("keeps nothing of an Agent that was removed, and leaves its removal alone", async () => {
    const f = fixture({ observation: { state: "closed", stage: "stopped", closedBy: "agent_removal", operationId: "close-1" } });
    const report = await f.collect("lead", { keep: true });
    expect(report).toMatchObject({ ok: false, error: { code: "agent_already_removed" } });
    expect(report.error.message).toContain("dure runs resume agent-lead --backend local");
    expect(f.operations()).not.toContain("agent_runtime.stop");
  });
});

it("takes --keep only for stop, once", () => {
  expect(parseAgentStopCommand(["lead", "--keep", "--json"])).toEqual({ rest: ["stop", "lead"], keep: true, json: true });
  expect(() => parseAgentStopCommand(["lead", "--keep", "--keep"])).toThrow("Usage:");
  expect(AGENT_STOP_HELP).toContain("From January 2027,\ndure stop keeps the Agent.");
});
