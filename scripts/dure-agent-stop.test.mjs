// `dure stop` (#2424): ends the session and keeps the Agent (`--keep` is
// accepted and does the same).
import { describe, expect, it, vi } from "vitest";
import { AGENT_STOP_HELP, collectAgentStop, formatAgentStopReport, parseAgentStopCommand }
  from "../cli/lib/agent-stop-command.mjs";
import { BackendProfileError } from "../cli/lib/backend-profiles.mjs";
import { BackendTransportError } from "../cli/lib/backend-transport.mjs";
import { savedClientPresentation, savedPane } from "./lib/dure-session-test-fixture.mjs";
import { binding, runtimeOf } from "./fixtures/send-backend.mjs";
import { request, succeededStructuredReceipt } from "./fixtures/agent-spawn-receipts.mjs";

const run = { agentId: "agent-lead", operationId: "spawn-lead", name: "lead", providerId: "claude", workspaceId: "workspace-1",
  projectId: "dure", launchState: "succeeded", createdAtMs: 1, updatedAtMs: 1 };

const PROFILES = ["local", "devbox"];
/** An Agent as the app lists it. On a server it names its SSH Host and, beside
 * it, the backend that runs it. */
const listed = (id, backend, name = "lead", binding = {}) => ({ id, name, project: "app", sessionId: `session-${id}`,
  runtimeBinding: backend === "local" ? { source: "local", hostId: "local", ...binding }
    : { source: "ssh", hostId: "host-Ab3xYz_1", backendProfileId: backend, ...binding } });

function fixture({ queue, capabilities = [], stop = { schemaVersion: 1, stopped: true }, runs = [run],
  receipt, agents = [], panes = [], registryState = "available", observation = { state: "unmanaged" } } = {}) {
  const placed = [];
  const requestBackend = vi.fn(async (_profile, request) => {
    if (request.operation === "agent_spawn.list") {
      const { selector } = request.body;
      return { result: { schemaVersion: 1, nextCursor: null, runs: runs.filter((one) => selector === undefined ||
        [one.name, one.agentId, one.operationId].includes(selector)) } };
    }
    if (request.operation === "agent_spawn.status") return { result: { schemaVersion: 1, receipt } };
    const answer = { "agent_runtime.stop": stop,
      "agent_conversation.inspect": { schemaVersion: 1, binding: { ...binding, agentId: request.body.agentId } },
      "agent_conversation.read_queue": queue ?? { schemaVersion: 1, page: { interactionSessionId: request.body.interactionSessionId,
        inputs: [{ sequence: 1, preview: "private" }], nextAfter: null } },
      "agent_runtime.projection.inspect": { schemaVersion: 1, agentId: request.body.agentId, ...observation } }[request.operation];
    if (answer instanceof Error) throw answer;
    if (!answer) throw new Error(`Unexpected operation: ${request.operation}`);
    return { result: answer };
  });
  const collect = (selector, options = {}) => collectAgentStop({ selector, registry: { state: registryState, agents, clientPresentation: savedClientPresentation(panes) },
    requestBackend, environment: {},
    resolveBackend: async (placement) => {
      const id = options.backendId ?? placement ?? "local";
      placed.push(id);
      if (!PROFILES.includes(id)) throw new BackendProfileError("backend_profiles_selector_invalid");
      return { profile: { id, transport: { kind: id === "local" ? "local" : "ssh" }, expected: { capabilities } } };
    }, ...options });
  return { collect, placed, requestBackend, operations: () => requestBackend.mock.calls.map(([, { operation }]) => operation) };
}

describe("dure stop", () => {
  it("reports the message still waiting after stopping a requested Chat wake", async () => {
    const f = fixture({ observation: runtimeOf("agent-lead", { state: "restarting", interactionProfile: "structured_protocol" }),
      capabilities: ["agent_runtime.projection.inspect", "agent_conversation.inspect", "agent_conversation.read_queue"] });
    const report = await f.collect("lead");
    expect(report).toMatchObject({ ok: true, kept: true, unsent: { queued: 1, draft: false } });
    expect(formatAgentStopReport(report, "lead")).toContain("1 message is waiting");
    expect(JSON.stringify(report)).not.toContain("private");
    expect(f.operations().slice(-3)).toEqual(["agent_runtime.stop", "agent_conversation.inspect", "agent_conversation.read_queue"]);
  });

  it("still stops when the waiting messages can't be counted, and says so", async () => {
    const f = fixture({ observation: runtimeOf("agent-lead", { state: "restarting", interactionProfile: "structured_protocol" }),
      capabilities: ["agent_runtime.projection.inspect", "agent_conversation.inspect", "agent_conversation.read_queue"],
      queue: new BackendTransportError("backend_transport_timeout", "no answer") });
    const report = await f.collect("lead");
    expect(report).toMatchObject({ ok: true, kept: true, unsent: { queued: null } });
    expect(formatAgentStopReport(report, "lead")).toContain("Could not check how many messages are waiting.");
  });

  it("ends the session and keeps the Agent, with no notice or removal", async () => {
    const f = fixture();
    const report = await f.collect("lead");
    expect(report).toEqual({ apiVersion: "dure.agent-stop/v1", ok: true, kept: true, agent: { id: "agent-lead", name: "lead" },
      next: { resume: ["runs", "resume", "agent-lead", "--backend", "local", "--confirm-restart"],
        remove: ["remove", "agent-lead", "--backend", "local", "--yes"] } });
    expect(report).not.toHaveProperty("notice");
    expect(report).not.toHaveProperty("stakeUnknown");
    expect(f.requestBackend.mock.calls.at(-1)[1]).toMatchObject({ operation: "agent_runtime.stop",
      body: { schemaVersion: 1, agentId: "agent-lead" } });
    expect(f.operations()).not.toContain("dispatch.stop.preview");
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
    const report = await f.collect("lead");
    const text = formatAgentStopReport(report, "lead");
    expect(report.ok).toBe(true);
    if (providerId === "antigravity") {
      expect(report.next.resume).toBeUndefined();
      expect(text).not.toContain("runs resume");
      expect(text).toContain("You can still read its conversation.");
    } else {
      expect(text).toContain("Start it again: dure runs resume " + agent.agentId + " --backend local --confirm-restart");
    }
  });

  it("goes to the backend the app's list places the Agent on", async () => {
    const f = fixture({ agents: [listed("agent-lead", "devbox")] });
    const report = await f.collect("lead");
    expect(report).toMatchObject({ ok: true, kept: true, next: { remove: ["remove", "agent-lead", "--backend", "devbox", "--yes"] } });
    expect(f.placed).toEqual(["devbox"]);
  });

  it("reports a refused, unreachable or invalid answer as a failure", async () => {
    const refused = fixture({ stop: new BackendTransportError("backend_transport_remote_error",
      { details: { code: "agent_runtime_source_retained" } }) });
    expect(await refused.collect("lead")).toMatchObject({ ok: false, agent: { id: "agent-lead" },
      error: { remoteCode: "agent_runtime_source_retained" } });
    expect(await fixture({ stop: { schemaVersion: 1, stopped: false } }).collect("lead"))
      .toMatchObject({ ok: false, error: { code: "agent_stop_response_invalid" } });
    expect(await fixture({ runs: [] }).collect("ghost")).toMatchObject({ ok: false, error: { code: "run_not_found" } });
    const unreachable = await fixture().collect("lead", {
      resolveBackend: async () => { throw new BackendTransportError("backend_transport_unavailable"); },
    });
    expect(unreachable).toMatchObject({ ok: false, error: { code: "backend_transport_unavailable" } });
    expect(unreachable).not.toHaveProperty("notice");
  });

  it("refuses an Agent on an SSH Host without a backend and points to dure remove", async () => {
    const agents = [listed("agent-ssh", undefined, "remote")];
    const report = await fixture({ agents, runs: [] }).collect("remote");
    expect(report).toMatchObject({ ok: false, agent: { id: "agent-ssh", name: "remote" },
      error: { code: "agent_not_on_backend" } });
    expect(report.error.message).toContain("dure remove");
  });
});

describe("dure stop acts on the one Agent it checked", () => {
  it("refuses an Agent the list places on another backend than --backend", async () => {
    for (const selector of ["lead", "agent-lead"]) {
      const f = fixture({ agents: [listed("agent-lead", "devbox")], runs: [] });
      const report = await f.collect(selector, { backendId: "local" });
      expect(report).toMatchObject({ ok: false, error: { code: "agent_on_other_backend" } });
      expect(report.error.message).toContain("--backend devbox");
      expect(f.operations()).not.toContain("agent_runtime.stop");
    }
  });

  it("refuses a name that several listed Agents share, unless --backend or a pane says which", async () => {
    const agents = [listed("agent-lead", "local"), listed("agent-other", "devbox")];
    const f = fixture({ agents });
    const report = await f.collect("lead");
    expect(report).toMatchObject({ ok: false, error: { code: "run_selector_ambiguous", candidates: [
      { agentId: "agent-lead" }, { agentId: "agent-other" }] } });
    expect(report.error.candidates.map(({ retry }) => retry.join(" "))).toEqual([
      "stop agent-lead --backend local", "stop agent-other --backend devbox"]);
    expect(f.operations()).toEqual([]);
    expect(formatAgentStopReport(report, "lead")).toContain("dure stop agent-other --backend devbox");

    expect(await f.collect("lead", { backendId: "local" })).toMatchObject({ ok: true, kept: true, agent: { id: "agent-lead" } });
    const shown = fixture({ agents, panes: [savedPane("pane-lead", { agentId: "agent-lead" })] });
    expect(await shown.collect("lead", { targetPanelId: "pane-lead" })).toMatchObject({ ok: true, kept: true, agent: { id: "agent-lead" } });
    expect(shown.placed).toEqual(["local"]);
    // The app's own way to name an Agent that has no pane.
    expect(await fixture({ agents }).collect("lead", { targetPanelId: "agent:agent-lead" }))
      .toMatchObject({ ok: true, kept: true, agent: { id: "agent-lead" } });
  });

  it("refuses when the pane shows another Agent or isn't listed", async () => {
    const f = fixture({ agents: [listed("agent-lead", "local"), listed("agent-other", "local", "other")],
      panes: [savedPane("pane-other", { agentId: "agent-other" })] });
    for (const targetPanelId of ["pane-other", "pane-unknown"]) {
      expect(await f.collect("lead", { targetPanelId })).toMatchObject({ ok: false, error: { code: "agent_not_in_pane" } });
    }
    // Nor does --backend turn a pane's Agent into another one of its name.
    const twins = fixture({ agents: [listed("agent-lead", "local"), listed("agent-there", "devbox")],
      panes: [savedPane("pane-there", { agentId: "agent-there" })] });
    for (const targetPanelId of ["pane-there", "agent:agent-there"]) {
      expect(await twins.collect("lead", { targetPanelId, backendId: "local" }))
        .toMatchObject({ ok: false, error: { code: "agent_on_other_backend" } });
    }
    expect([f.operations(), twins.operations()]).toEqual([[], []]);
    // A pane that followed its conversation keeps its ID and shows another Agent.
    const moved = fixture({ agents: [listed("agent-lead", "local"), listed("agent-old", "local", "old")],
      panes: [savedPane("agent:agent-old", { agentId: "agent-lead" })] });
    expect(await moved.collect("lead", { targetPanelId: "agent:agent-old" })).toMatchObject({ ok: true, kept: true, agent: { id: "agent-lead" } });
    expect(await moved.collect("agent-old", { targetPanelId: "agent:agent-old" }))
      .toMatchObject({ ok: false, error: { code: "agent_not_in_pane" } });
  });

  it("takes a Run on --backend that shares its name with an Agent listed elsewhere", async () => {
    for (const agents of [[listed("agent-here", "local")], [listed("agent-here", "local"), listed("agent-there", "vm-2")]]) {
      const f = fixture({ agents });
      expect(await f.collect("lead", { backendId: "devbox" })).toMatchObject({ ok: true, kept: true, agent: { id: "agent-lead" } });
      expect(f.placed[0]).toBe("devbox");
      expect(await fixture({ agents, runs: [] }).collect("lead", { backendId: "devbox" })).toMatchObject({ ok: false,
        error: { code: agents.length === 1 ? "agent_on_other_backend" : "run_selector_ambiguous" } });
    }
    // An exact ID means that Agent, and no Run that has the ID for a name.
    const namesake = fixture({ agents: [listed("agent-here", "local")], runs: [{ ...run, name: "agent-here" }] });
    expect(await namesake.collect("agent-here", { backendId: "devbox" }))
      .toMatchObject({ ok: false, error: { code: "agent_on_other_backend" } });
    // Also by its exact ID, when the list names only the Host it is on.
    const hostOnly = fixture({ agents: [listed("agent-lead", undefined)] });
    expect(await hostOnly.collect("agent-lead", { backendId: "devbox" })).toMatchObject({ ok: true, kept: true, agent: { id: "agent-lead" } });
  });

  it("refuses by name while the app's list can't be read in full", async () => {
    for (const registryState of ["partial", "invalid"]) {
      const f = fixture({ registryState, agents: [] });
      expect(await f.collect("lead")).toMatchObject({ ok: false, error: { code: "agent_list_incomplete" } });
      expect(f.operations()).not.toContain("agent_runtime.stop");
      for (const exact of ["agent-lead", "spawn-lead"]) {
        expect(await f.collect(exact)).toMatchObject({ ok: true, kept: true, agent: { id: "agent-lead" } });
      }
      expect(await fixture({ registryState, runs: [] }).collect("agent-gone"))
        .toMatchObject({ ok: false, error: { code: "run_not_found" } });
    }
  });

  it("stops the listed Agent, not a Run that once had its name", async () => {
    const f = fixture({ agents: [listed("agent-new", "local")], runs: [run, { ...run, agentId: "agent-new",
      operationId: "spawn-new", name: "first-name" }] });
    const report = await f.collect("lead");
    expect(report).toMatchObject({ ok: true, kept: true, agent: { id: "agent-new" } });
    expect(f.requestBackend.mock.calls.map(([, request]) => request).find(({ operation }) => operation === "agent_runtime.stop").body.agentId)
      .toBe("agent-new");
  });

  // A word that names one Agent and begins another's ID selects neither,
  // as for dure remove (#2924), and a beginning alone selects by the ID.
  it("refuses a word that is one Agent's name and the beginning of another's ID", async () => {
    const part = (head) => head.padEnd(32, "0");
    const recorded = { ...run, agentId: `agent-${part("970661a0")}`, operationId: `spawn-${part("970661a0")}`,
      name: "worker" };
    const named = listed(`agent-${part("aaaaaaaa")}`, "local", "970661a0");
    for (const mode of [{}, { backendId: "devbox" }]) {
      const f = fixture({ agents: [named], runs: [recorded] });
      const report = await f.collect("970661a0", mode);
      expect(report).toMatchObject({ ok: false, error: { code: "run_selector_ambiguous",
        candidates: [{ agentId: named.id }, { agentId: recorded.agentId }] } });
      const again = (id) => ["dure stop", id, ...(mode.backendId ? ["--backend", mode.backendId] : [])].join(" ");
      // Each retry is the beginning that fits it alone, never the refused word.
      expect(formatAgentStopReport(report, "970661a0").split("\n").filter((line) => line.startsWith("    ")))
        .toEqual([`    ${again("aaaaaaaa")}`, `    ${again("970661a00")}`]);
      expect(f.operations().filter((operation) => operation !== "agent_spawn.list")).toEqual([]);
    }
    const f = fixture({ agents: [named], runs: [recorded] });
    expect(await f.collect("970661")).toMatchObject({ ok: true, kept: true, agent: { id: recorded.agentId } });
  });

  it("keeps nothing of an Agent that was removed, and leaves its removal alone", async () => {
    const f = fixture({ observation: { state: "closed", stage: "stopped", closedBy: "agent_removal", operationId: "close-1" } });
    const report = await f.collect("lead");
    expect(report).toMatchObject({ ok: false, error: { code: "agent_already_removed" } });
    expect(report.error.message).toContain("dure runs resume agent-lead --backend local");
    expect(f.operations()).not.toContain("agent_runtime.stop");

    const older = fixture({ observation: { state: "closed", stage: "stopped", operationId: "close-1" } });
    expect(await older.collect("lead")).toMatchObject({ ok: false, error: { code: "agent_already_ended" } });
    expect(older.operations()).not.toContain("agent_runtime.stop");
  });

  it("sends caller on agent_runtime.stop only when the backend advertises agent_runtime.stop.caller.v1", async () => {
    const CALLER_CAP = "agent_runtime.stop.caller.v1";
    const env = { DURE_AGENT_ID: "agent-parent" };

    // Older backend without the capability gets no caller field.
    const older = fixture({ capabilities: [] });
    expect((await older.collect("lead", { environment: env })).ok).toBe(true);
    expect(older.requestBackend.mock.calls.at(-1)[1]).toMatchObject({
      operation: "agent_runtime.stop",
      requiredCapabilities: ["agent_runtime.stop"],
      body: { schemaVersion: 1, agentId: "agent-lead" },
    });
    expect(older.requestBackend.mock.calls.at(-1)[1].body.caller).toBeUndefined();

    // Newer local backend gets caller and requires the capability.
    const newer = fixture({ capabilities: [CALLER_CAP] });
    expect((await newer.collect("lead", { environment: env })).ok).toBe(true);
    expect(newer.requestBackend.mock.calls.at(-1)[1]).toMatchObject({
      operation: "agent_runtime.stop",
      requiredCapabilities: ["agent_runtime.stop", CALLER_CAP],
      body: { schemaVersion: 1, agentId: "agent-lead", caller: { agentId: "agent-parent" } },
    });

    // Terminal session caller sends { session: { sessionId, workspaceId } }.
    const term = fixture({ capabilities: [CALLER_CAP] });
    expect((await term.collect("lead", {
      environment: { HMUX_SESSION_ID: "sess-1", HMUX_WORKSPACE_ID: "ws-1" },
    })).ok).toBe(true);
    expect(term.requestBackend.mock.calls.at(-1)[1].body.caller).toEqual({
      session: { sessionId: "sess-1", workspaceId: "ws-1" },
    });

    // Remote SSH backend with client_outbox.v1 gets callerClient instead of local caller.
    const validClientId = "client-1234567890abcdef";
    const remote = fixture({ capabilities: [CALLER_CAP, "client_outbox.v1"] });
    expect((await remote.collect("lead", {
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
    const failedIdentify = fixture({ capabilities: [CALLER_CAP, "client_outbox.v1"] });
    expect((await failedIdentify.collect("lead", {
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

it("accepts plain stop, --keep once, and --yes; help states stop keeps and remove removes", () => {
  expect(parseAgentStopCommand(["lead", "--json"])).toEqual({ rest: ["stop", "lead"], json: true });
  expect(parseAgentStopCommand(["lead", "--keep", "--json"])).toEqual({ rest: ["stop", "lead"], keep: true, json: true });
  expect(parseAgentStopCommand(["lead", "--yes", "--json"])).toEqual({ rest: ["stop", "lead"], yes: true, json: true });
  expect(() => parseAgentStopCommand(["lead", "--keep", "--keep"])).toThrow("Usage:");
  expect(AGENT_STOP_HELP).toContain("--keep is the default and is still accepted.");
  expect(AGENT_STOP_HELP).toContain("To remove an Agent and its panes for good, use dure remove.");
  expect(AGENT_STOP_HELP).not.toContain("January 2027");
});
