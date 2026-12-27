// `dure stop` (#2424): --keep ends the session and keeps the Agent; a plain
// stop still removes it until January 2027, unless that would lose something.
import { describe, expect, it, vi } from "vitest";
import { describeAgentStake } from "../cli/lib/agent-stake.mjs";
import { AGENT_STOP_HELP, collectAgentStop, formatAgentStopReport, parseAgentStopCommand }
  from "../cli/lib/agent-stop-command.mjs";
import { BackendProfileError } from "../cli/lib/backend-profiles.mjs";
import { BackendTransportError } from "../cli/lib/backend-transport.mjs";
import { savedClientPresentation, savedPane } from "./lib/dure-session-test-fixture.mjs";
import { request, succeededStructuredReceipt } from "./fixtures/agent-spawn-receipts.mjs";

const STAKE = "agent_runtime.stake.inspect.v1";
const run = { agentId: "agent-lead", operationId: "spawn-lead", name: "lead", providerId: "claude", workspaceId: "workspace-1",
  projectId: "dure", launchState: "succeeded", createdAtMs: 1, updatedAtMs: 1 };
const nothing = { schemaVersion: 1, manages: 0, goal: null, unreadMessages: 0 };

const PROFILES = ["local", "devbox"];
/** An Agent as the app lists it. On a server it names its SSH Host and, beside
 * it, the backend that runs it. */
const listed = (id, backend, name = "lead", binding = {}) => ({ id, name, project: "app", sessionId: `session-${id}`,
  runtimeBinding: backend === "local" ? { source: "local", hostId: "local", ...binding }
    : { source: "ssh", hostId: "host-Ab3xYz_1", backendProfileId: backend, ...binding } });

function fixture({ stake = nothing, capabilities = [STAKE], stop = { schemaVersion: 1, stopped: true }, runs = [run],
  receipt, agents = [], panes = [], registryState = "available", observation = { state: "unmanaged" } } = {}) {
  const app = [];
  const placed = [];
  const requestBackend = vi.fn(async (_profile, request) => {
    if (request.operation === "agent_spawn.list") {
      const { selector } = request.body;
      return { result: { schemaVersion: 1, nextCursor: null, runs: runs.filter((one) => selector === undefined ||
        [one.name, one.agentId, one.operationId].includes(selector)) } };
    }
    if (request.operation === "agent_spawn.status") return { result: { schemaVersion: 1, receipt } };
    const answer = { [STAKE]: stake, "agent_runtime.stop": stop,
      "agent_runtime.projection.inspect": { schemaVersion: 1, agentId: request.body.agentId, ...observation } }[request.operation];
    if (answer instanceof Error) throw answer;
    if (!answer) throw new Error(`Unexpected operation: ${request.operation}`);
    return { result: answer };
  });
  const collect = (selector, options = {}) => collectAgentStop({ selector, registry: { state: registryState, agents, clientPresentation: savedClientPresentation(panes) },
    appServer: { port: 4321, token: "t" }, requestBackend, environment: {},
    requestApp: async (_url, init) => {
      app.push(JSON.parse(init.body));
      return new Response(JSON.stringify({ ok: true, agent: { id: run.agentId, name: run.name },
        dispatchStop: { status: "workspace_preserved", workspaceDisposition: "preserve" } }));
    },
    resolveBackend: async (placement) => {
      const id = options.backendId ?? placement ?? "local";
      placed.push(id);
      if (!PROFILES.includes(id)) throw new BackendProfileError("backend_profiles_selector_invalid");
      return { profile: { id, transport: { kind: id === "local" ? "local" : "ssh" }, expected: { capabilities } } };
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

  it.each(["codex", "claude", "antigravity"])("offers a restart only for a resumable %s cloud thread", async (providerId) => {
    const receipt = succeededStructuredReceipt(request({ providerId, worktree: { kind: "cloud",
      ...(providerId === "antigravity" ? { environmentId: "project_a" } : {}) } }));
    const agent = { ...run, providerId, operationId: receipt.operationId, agentId: receipt.plan.agentId };
    const f = fixture({ runs: [agent], receipt });
    const report = await f.collect("lead", { keep: true });
    const text = formatAgentStopReport(report, "lead");
    expect(report.ok).toBe(true);
    if (providerId === "antigravity") {
      expect(report.next.resume).toBeUndefined();
      expect(text).not.toContain("runs resume");
      expect(text).toContain("You can still read its conversation.");
    } else {
      expect(text).toContain('Start it again: dure runs resume ' + agent.agentId + ' --backend local --confirm-restart');
    }
  });

  it("goes to the backend the app's list places the Agent on", async () => {
    const f = fixture({ agents: [listed("agent-lead", "devbox")] });
    const report = await f.collect("lead", { keep: true });
    expect(report).toMatchObject({ ok: true, next: { remove: ["remove", "agent-lead", "--backend", "devbox", "--yes"] } });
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
    const resolveBackend = async () => { throw new BackendTransportError("backend_transport_unavailable"); };
    const report = await f.collect("lead", { resolveBackend });
    expect(report).toMatchObject({ ok: false, error: { code: "agent_stop_unchecked", cause: "backend_transport_unavailable" } });
    expect(f.app).toEqual([]);

    // A name alone gets no command: the app could take it for another Agent,
    // such as the one it lists on another backend.
    for (const f of [fixture(), fixture({ agents: [listed("agent-here", "local")] })]) {
      const unnamed = await f.collect("lead", { resolveBackend, backendId: "devbox" });
      expect(unnamed).not.toHaveProperty("next");
      expect(formatAgentStopReport(unnamed, "lead")).toContain("use its exact Agent ID with dure stop --keep or dure remove.");
      expect(f.app).toEqual([]);
    }
    // The commands name the Agent and the backend that the list gave.
    const known = await fixture({ agents: [listed("agent-new", "devbox")] }).collect("lead", { resolveBackend });
    expect(known.next).toEqual({ keep: ["stop", "agent-new", "--keep", "--backend", "devbox"],
      remove: ["remove", "agent-new", "--backend", "devbox", "--yes"] });
  });

  it("removes on a backend older than the check, and says that it couldn't check", async () => {
    const f = fixture({ capabilities: [] });
    const report = await f.collect("lead");
    expect(report).toMatchObject({ ok: true, stakeUnknown: "backend_too_old" });
    expect(formatAgentStopReport(report, "lead")).toContain("This backend is too old to say whether the Agent managed others");
  });

  it("asks by its ID about a listed Agent whose runtime the backend no longer has", async () => {
    const agents = [{ id: "agent-old", name: "old-agent", project: "app", sessionId: "session-old" }];
    const lead = fixture({ runs: [], agents, stake: { ...nothing, manages: 2 } });
    expect(await lead.collect("app/old-agent")).toMatchObject({ ok: false, error: { code: "agent_stop_would_lose" },
      agent: { id: "agent-old", name: "old-agent" } });
    expect(lead.app).toEqual([]);

    // One the backend has no record of has nothing there to lose.
    const unknown = fixture({ runs: [], agents, stake: new BackendTransportError("backend_transport_remote_error",
      { details: { code: "agent_runtime_stake_agent_not_found" } }) });
    const report = await unknown.collect("app/old-agent");
    expect(report).toMatchObject({ ok: true });
    expect(report).not.toHaveProperty("stakeUnknown");
    expect(unknown.app).toEqual([{ name: "agent-old", confirm: true }]);
    expect(unknown.placed).toEqual(["local"]);
  });

  it("hands the app no name that neither the list nor the backend knows", async () => {
    const f = fixture({ runs: [] });
    expect(await f.collect("ghost")).toMatchObject({ ok: false, error: { code: "run_not_found" } });
    expect(f.app).toEqual([]);
  });

  it("removes an Agent on an SSH Host without a backend, and says that nothing could be checked", async () => {
    const agents = [listed("agent-ssh", undefined, "remote")];
    const f = fixture({ agents, runs: [] });
    const report = await f.collect("remote");
    expect(report).toMatchObject({ ok: true, stakeUnknown: "no_backend" });
    expect(formatAgentStopReport(report, "remote")).toContain("No Dure backend ran this Agent");
    expect(f.app).toEqual([{ name: "agent-ssh", confirm: true }]);
    expect(await fixture({ agents, runs: [] }).collect("remote", { keep: true }))
      .toMatchObject({ ok: false, error: { code: "agent_not_on_backend" } });
  });
});

describe("dure stop acts on the one Agent it checked", () => {
  const modes = [["plain", {}], ["--keep", { keep: true }]];

  it.each(modes)("refuses a %s stop of an Agent the list places on another backend than --backend", async (_mode, mode) => {
    for (const selector of ["lead", "agent-lead"]) {
      const f = fixture({ agents: [listed("agent-lead", "devbox")], stake: { ...nothing, manages: 6 }, runs: [] });
      const report = await f.collect(selector, { ...mode, backendId: "local" });
      expect(report).toMatchObject({ ok: false, error: { code: "agent_on_other_backend" } });
      expect(report.error.message).toContain("--backend devbox");
      expect(f.app).toEqual([]);
      expect(f.operations()).not.toContain("agent_runtime.stop");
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
    const shown = fixture({ agents, panes: [savedPane("pane-lead", { agentId: "agent-lead" })] });
    expect(await shown.collect("lead", { ...mode, targetPanelId: "pane-lead" })).toMatchObject({ ok: true, agent: { id: "agent-lead" } });
    expect(shown.placed).toEqual(["local"]);
    // The app's own way to name an Agent that has no pane.
    expect(await fixture({ agents }).collect("lead", { ...mode, targetPanelId: "agent:agent-lead" }))
      .toMatchObject({ ok: true, agent: { id: "agent-lead" } });
  });

  it.each(modes)("refuses a %s stop when the pane shows another Agent or isn't listed", async (_mode, mode) => {
    const f = fixture({ agents: [listed("agent-lead", "local"), listed("agent-other", "local", "other")],
      panes: [savedPane("pane-other", { agentId: "agent-other" })] });
    for (const targetPanelId of ["pane-other", "pane-unknown"]) {
      expect(await f.collect("lead", { ...mode, targetPanelId })).toMatchObject({ ok: false, error: { code: "agent_not_in_pane" } });
    }
    // Nor does --backend turn a pane's Agent into another one of its name.
    const twins = fixture({ agents: [listed("agent-lead", "local"), listed("agent-there", "devbox")],
      panes: [savedPane("pane-there", { agentId: "agent-there" })] });
    for (const targetPanelId of ["pane-there", "agent:agent-there"]) {
      expect(await twins.collect("lead", { ...mode, targetPanelId, backendId: "local" }))
        .toMatchObject({ ok: false, error: { code: "agent_on_other_backend" } });
    }
    expect([f.app, f.operations(), twins.app, twins.operations()]).toEqual([[], [], [], []]);
    // A pane that followed its conversation keeps its ID and shows another Agent.
    const moved = fixture({ agents: [listed("agent-lead", "local"), listed("agent-old", "local", "old")],
      panes: [savedPane("agent:agent-old", { agentId: "agent-lead" })] });
    expect(await moved.collect("lead", { ...mode, targetPanelId: "agent:agent-old" })).toMatchObject({ ok: true, agent: { id: "agent-lead" } });
    expect(await moved.collect("agent-old", { ...mode, targetPanelId: "agent:agent-old" }))
      .toMatchObject({ ok: false, error: { code: "agent_not_in_pane" } });
  });

  it.each(modes)("takes a %s stop of a Run on --backend that shares its name with an Agent listed elsewhere", async (_mode, mode) => {
    for (const agents of [[listed("agent-here", "local")], [listed("agent-here", "local"), listed("agent-there", "vm-2")]]) {
      const f = fixture({ agents });
      expect(await f.collect("lead", { ...mode, backendId: "devbox" })).toMatchObject({ ok: true, agent: { id: "agent-lead" } });
      expect(f.placed[0]).toBe("devbox");
      expect(await fixture({ agents, runs: [] }).collect("lead", { ...mode, backendId: "devbox" })).toMatchObject({ ok: false,
        error: { code: agents.length === 1 ? "agent_on_other_backend" : "run_selector_ambiguous" } });
    }
    // An exact ID means that Agent, and no Run that has the ID for a name.
    const namesake = fixture({ agents: [listed("agent-here", "local")], runs: [{ ...run, name: "agent-here" }] });
    expect(await namesake.collect("agent-here", { ...mode, backendId: "devbox" }))
      .toMatchObject({ ok: false, error: { code: "agent_on_other_backend" } });
    // Also by its exact ID, when the list names only the Host it is on.
    const hostOnly = fixture({ agents: [listed("agent-lead", undefined)] });
    expect(await hostOnly.collect("agent-lead", { ...mode, backendId: "devbox" })).toMatchObject({ ok: true, agent: { id: "agent-lead" } });
  });

  it.each(modes)("refuses a %s stop by name while the app's list can't be read in full", async (_mode, mode) => {
    for (const registryState of ["partial", "invalid"]) {
      const f = fixture({ registryState, agents: [] });
      expect(await f.collect("lead", mode)).toMatchObject({ ok: false, error: { code: "agent_list_incomplete" } });
      expect(f.app).toEqual([]);
      expect(f.operations()).not.toContain("agent_runtime.stop");
      for (const exact of ["agent-lead", "spawn-lead"]) {
        expect(await f.collect(exact, mode)).toMatchObject({ ok: true, agent: { id: "agent-lead" } });
      }
      expect(await fixture({ registryState, runs: [] }).collect("agent-gone", mode))
        .toMatchObject({ ok: false, error: { code: "run_not_found" } });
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

  // A word that names one Agent and begins another's ID selects neither,
  // as for dure remove (#2924), and a beginning alone selects by the ID.
  it("refuses a word that is one Agent's name and the beginning of another's ID", async () => {
    const part = (head) => head.padEnd(32, "0");
    const recorded = { ...run, agentId: `agent-${part("970661a0")}`, operationId: `spawn-${part("970661a0")}`,
      name: "worker" };
    const named = listed(`agent-${part("aaaaaaaa")}`, "local", "970661a0");
    for (const mode of [{}, { keep: true }, { backendId: "devbox" }]) {
      const f = fixture({ agents: [named], runs: [recorded] });
      const report = await f.collect("970661a0", mode);
      expect(report).toMatchObject({ ok: false, error: { code: "run_selector_ambiguous",
        candidates: [{ agentId: named.id }, { agentId: recorded.agentId }] } });
      const again = (id) => ["dure stop", id, ...(mode.keep ? ["--keep"] : []),
        ...(mode.backendId ? ["--backend", mode.backendId] : []), ...(mode.keep ? [] : ["--yes"])].join(" ");
      // Each retry is the beginning that fits it alone, never the refused word.
      expect(formatAgentStopReport(report, "970661a0").split("\n").filter((line) => line.startsWith("    ")))
        .toEqual([`    ${again("aaaaaaaa")}`, `    ${again("970661a00")}`]);
      expect(f.app).toEqual([]);
      expect(f.operations().filter((operation) => operation !== "agent_spawn.list")).toEqual([]);
    }
    const f = fixture({ agents: [named], runs: [recorded] });
    expect(await f.collect("970661", { keep: true })).toMatchObject({ ok: true, agent: { id: recorded.agentId } });
  });

  it("keeps nothing of an Agent that was removed, and leaves its removal alone", async () => {
    const f = fixture({ observation: { state: "closed", stage: "stopped", closedBy: "agent_removal", operationId: "close-1" } });
    const report = await f.collect("lead", { keep: true });
    expect(report).toMatchObject({ ok: false, error: { code: "agent_already_removed" } });
    expect(report.error.message).toContain("dure runs resume agent-lead --backend local");
    expect(f.operations()).not.toContain("agent_runtime.stop");

    const older = fixture({ observation: { state: "closed", stage: "stopped", operationId: "close-1" } });
    expect(await older.collect("lead", { keep: true })).toMatchObject({ ok: false, error: { code: "agent_already_ended" } });
    expect(older.operations()).not.toContain("agent_runtime.stop");
  });

  it("sends caller on agent_runtime.stop only when the backend advertises agent_runtime.stop.caller.v1", async () => {
    const CALLER_CAP = "agent_runtime.stop.caller.v1";
    const env = { DURE_AGENT_ID: "agent-parent" };

    // Older backend without the capability gets no caller field.
    const older = fixture({ capabilities: [STAKE] });
    expect((await older.collect("lead", { keep: true, environment: env })).ok).toBe(true);
    expect(older.requestBackend.mock.calls.at(-1)[1]).toMatchObject({
      operation: "agent_runtime.stop",
      requiredCapabilities: ["agent_runtime.stop"],
      body: { schemaVersion: 1, agentId: "agent-lead" },
    });
    expect(older.requestBackend.mock.calls.at(-1)[1].body.caller).toBeUndefined();

    // Newer local backend gets caller and requires the capability.
    const newer = fixture({ capabilities: [STAKE, CALLER_CAP] });
    expect((await newer.collect("lead", { keep: true, environment: env })).ok).toBe(true);
    expect(newer.requestBackend.mock.calls.at(-1)[1]).toMatchObject({
      operation: "agent_runtime.stop",
      requiredCapabilities: ["agent_runtime.stop", CALLER_CAP],
      body: { schemaVersion: 1, agentId: "agent-lead", caller: { agentId: "agent-parent" } },
    });

    // Terminal session caller sends { session: { sessionId, workspaceId } }.
    const term = fixture({ capabilities: [STAKE, CALLER_CAP] });
    expect((await term.collect("lead", {
      keep: true,
      environment: { HMUX_SESSION_ID: "sess-1", HMUX_WORKSPACE_ID: "ws-1" },
    })).ok).toBe(true);
    expect(term.requestBackend.mock.calls.at(-1)[1].body.caller).toEqual({
      session: { sessionId: "sess-1", workspaceId: "ws-1" },
    });

    // Remote SSH backend with client_outbox.v1 gets callerClient instead of local caller.
    const validClientId = "client-1234567890abcdef";
    const remote = fixture({ capabilities: [STAKE, CALLER_CAP, "client_outbox.v1"] });
    expect((await remote.collect("lead", {
      keep: true,
      backendId: "devbox",
      environment: env,
      identify: async () => ({ clientId: validClientId, agentId: "agent-parent" }),
    })).ok).toBe(true);
    expect(remote.requestBackend.mock.calls.at(-1)[1]).toMatchObject({
      operation: "agent_runtime.stop",
      requiredCapabilities: ["agent_runtime.stop", CALLER_CAP],
      body: {
        schemaVersion: 1,
        agentId: "agent-lead",
        callerClient: { clientId: validClientId, agentId: "agent-parent" },
      },
    });
    expect(remote.requestBackend.mock.calls.at(-1)[1].body.caller).toBeUndefined();

    // A failing caller lookup never stops the stop itself.
    const failedIdentify = fixture({ capabilities: [STAKE, CALLER_CAP, "client_outbox.v1"] });
    expect((await failedIdentify.collect("lead", {
      keep: true,
      backendId: "devbox",
      environment: env,
      identify: async () => { throw new Error("local backend unreachable"); },
    })).ok).toBe(true);
    expect(failedIdentify.requestBackend.mock.calls.at(-1)[1]).toMatchObject({
      operation: "agent_runtime.stop",
      requiredCapabilities: ["agent_runtime.stop"],
      body: { schemaVersion: 1, agentId: "agent-lead" },
    });
    expect(failedIdentify.requestBackend.mock.calls.at(-1)[1].body.callerClient).toBeUndefined();
  });
});

it("takes --keep only for stop, once", () => {
  expect(parseAgentStopCommand(["lead", "--keep", "--json"])).toEqual({ rest: ["stop", "lead"], keep: true, json: true });
  expect(() => parseAgentStopCommand(["lead", "--keep", "--keep"])).toThrow("Usage:");
  expect(AGENT_STOP_HELP).toContain("From January 2027,\ndure stop keeps the Agent.");
});
