// The name `dure ls` shows for an Agent is the name the other commands take
// (#2690): what its backend calls it now, also while the app is closed and its
// list still has an earlier name.
import { afterEach, describe, expect, it, vi } from "vitest";
import { readAgentNames } from "../cli/lib/agent-name.mjs";
import { collectAgentRemoval } from "../cli/lib/agent-remove-command.mjs";
import { collectAgentStop } from "../cli/lib/agent-stop-command.mjs";
import { parseOpts } from "../cli/lib/cli-options.mjs";
import { callerScopedAgent, chooseLiveAgent } from "../cli/lib/live-agent-choice.mjs";
import { duplicateAgentLine, liveAgentNames } from "../cli/lib/live-agent-names.mjs";
import { resolveRunAgent } from "../cli/lib/run-agent-selection.mjs";
import { runSendCommand } from "../cli/lib/send-command.mjs";
import { collectWait, parseWaitArguments } from "../cli/lib/wait-command.mjs";
import { refusal, runOf, sendBackend } from "./fixtures/send-backend.mjs";

const NAMING = ["agent_manager.v1", "agent_name.v1"];
const LINKS = "agent_manager.links";
const STAKE = "agent_runtime.stake.inspect.v1";
const hex = (head) => head.padEnd(32, "0");
const A = `agent-${hex("aaaa1111")}`;
const B = `agent-${hex("bbbb2222")}`;
const sessionOf = (id) => ({ sessionId: `session-${id.slice(6)}`, workspaceId: `workspace-${id.slice(6)}` });

/** An Agent as the app last listed it: under `displayName`, or under its ID
 * when nobody named it there. */
const listed = (id, displayName = id, more = {}) => ({ id, name: id, displayName, project: "fixture",
  sessionId: sessionOf(id).sessionId,
  runtimeBinding: { runtime: "hmux_managed_v1", source: "local", hostId: "local", ...sessionOf(id) }, ...more });

/** A backend that runs `ids` in terminals and keeps the names `kept` (Agent
 * ID to name), as `agent_manager.links` answers them. */
function machine(kept, { ids = [A, B], capabilities = NAMING, answers = {}, ...options } = {}) {
  return sendBackend({ capabilities,
    agents: Object.fromEntries(ids.map((id) => [id, { interactionProfile: "native_cli", ...sessionOf(id) }])),
    answers: {
      [LINKS]: ({ body }) => ({ schemaVersion: 1, links: [], unread: [],
        names: Object.fromEntries(body.agentIds.filter((id) => kept[id] !== undefined).map((id) => [id, kept[id]])) }),
      "agent_runtime.stop": { schemaVersion: 1, stopped: true },
      [STAKE]: { schemaVersion: 1, manages: 1, goal: null, unreadMessages: 0 },
      ...answers,
    }, ...options });
}

const registryOf = (agents) => ({ state: "available", agents });
const asked = (f, operation = LINKS) => f.requests.filter((request) => request.operation === operation);
/** What a command asked the backend to change. */
const changes = (f) => f.operations().filter((operation) => /stop|remove|discard|dispatch/u.test(operation) && operation !== STAKE);

const stop = (f, selector, agents, options = {}) => collectAgentStop({ selector, registry: registryOf(agents),
  requestBackend: f.requestBackend, resolveBackend: async () => f.backend, ...options });

/** `dure send WORD hi`, and the Agent the message went to. */
async function send(f, word, agents) {
  const failures = [];
  const sendTracked = vi.fn(async () => ({ sessionId: "s", workspaceId: "w",
    receipt: { kind: "durable_message", interactionId: "message.1", receiptPath: "/private/message.1.json", deliveries: [] } }));
  vi.spyOn(process.stdout, "write").mockImplementation(() => true);
  vi.spyOn(process.stderr, "write").mockImplementation(() => true);
  await runSendCommand([word, "hi"], { parseOptions: parseOpts, loadRegistry: () => registryOf(agents),
    send: vi.fn(), sendExactSession: vi.fn(), sendTracked, sendDelivery: async () => "inbox",
    targetBackend: async () => f.backend, requestBackend: f.requestBackend, environment: {},
    fail: (message) => { failures.push(message); } });
  return { failures, to: sendTracked.mock.calls[0]?.[0] };
}

const read = (f, word, agents) => callerScopedAgent(registryOf(agents), word, "read",
  (message) => { throw new Error(message); }, { backendOf: async () => f.backend, requestBackend: f.requestBackend });

async function wait(f, word, agents) {
  return collectWait(parseWaitArguments([word, "--timeout", "0"]), {
    registry: registryOf(agents), runBackend: async () => f.backend, agentBackend: async () => f.backend,
    requestBackend: f.requestBackend, environment: {}, observeRun: async () => null, findChatAgent: async () => ({ agentId: null }),
    listRuns: async ({ selector, cursor }) => ({ page: (await f.requestBackend(null, { operation: "agent_spawn.list",
      body: { ...(selector ? { selector } : {}), ...(cursor ? { after: cursor } : {}) } })).result }),
    querySession: async (query) => (query.action === "list"
      ? { kind: "dure.sessions.list", inventoryComplete: true, truncation: {}, sessions: [sessionOf(A), sessionOf(B)] }
      : { error: { code: "fixture_stops_here" } }) });
}

afterEach(() => vi.restoreAllMocks());

// The app is closed. Its list has B, named `reviewer`, and A. Then B was
// renamed `planner` and A `reviewer`, as `dure ls` now shows them.
describe("a name that passed from one Agent to another while the app was closed", () => {
  const swapped = () => machine({ [A]: "reviewer", [B]: "planner" });
  const stale = () => [listed(B, "reviewer"), listed(A)];

  it("stops the Agent that has the name now, and keeps it", async () => {
    const f = swapped();
    const report = await stop(f, "reviewer", stale(), { keep: true });
    expect(report).toMatchObject({ ok: true, kept: true, agent: { id: A } });
    expect(asked(f, "agent_runtime.stop").map(({ body }) => body.agentId)).toEqual([A]);
  });

  it("weighs a plain stop for the Agent that has the name now", async () => {
    const f = swapped();
    f.backend.profile.expected.capabilities.push(STAKE);
    const report = await stop(f, "reviewer", stale());
    expect(report).toMatchObject({ ok: false, error: { code: "agent_stop_would_lose" }, agent: { id: A } });
    expect(asked(f, STAKE).map(({ body }) => body.agentId)).toEqual([A]);
    expect(changes(f)).toEqual([]);
  });

  it("removes the Agent that has the name now by its ID, so that the app can't take the word for another", async () => {
    const f = swapped();
    const app = [];
    await collectAgentRemoval({ selector: "reviewer", registry: registryOf(stale()), requestBackend: f.requestBackend,
      resolveBackend: async () => f.backend, appServer: { port: 4321, token: "t" },
      requestApp: async (_url, init) => {
        app.push(JSON.parse(init.body));
        return new Response(JSON.stringify({ ok: true, agent: { id: A, name: "reviewer" },
          dispatchStop: { status: "workspace_preserved", workspaceDisposition: "preserve" } }));
      } });
    expect(app.map(({ name }) => name)).toEqual([A]);
  });

  it("sends to the Agent that has the name now", async () => {
    const { failures, to } = await send(swapped(), "reviewer", stale());
    expect(failures).toEqual([]);
    expect(to).toMatchObject({ id: A });
  });

  it("reads the Agent that has the name now", async () => {
    expect(await read(swapped(), "reviewer", stale())).toMatchObject({ id: A });
  });

  it("waits for the Agent that has the name now", async () => {
    expect((await wait(swapped(), "reviewer", stale())).target).toMatchObject(sessionOf(A));
  });

  it("finds the renamed Agent by its new name, and no longer by the one it had", async () => {
    const renamed = () => machine({ [B]: "planner" });
    expect(await read(renamed(), "planner", stale())).toMatchObject({ id: B });
    expect((await send(renamed(), "planner", stale())).to).toMatchObject({ id: B });
    // Nobody has the old name now: it selects nothing, as a Run's old name.
    const f = renamed();
    const report = await stop(f, "reviewer", stale(), { keep: true });
    expect(report).toMatchObject({ ok: false, error: { code: "run_not_found" } });
    expect(changes(f)).toEqual([]);
    expect(await read(renamed(), "reviewer", stale())).toBeUndefined();
  });

  it("asks each backend for its names once in a command", async () => {
    const f = swapped();
    await stop(f, "reviewer", stale(), { keep: true });
    expect(asked(f).map(({ body }) => [...body.agentIds].sort())).toEqual([[A, B]]);
    const g = swapped();
    await wait(g, "reviewer", stale());
    expect(asked(g)).toHaveLength(1);
  });
});

describe("a name in plain words that passed to another Agent", () => {
  const swapped = () => machine({ [A]: "Phone messages", [B]: "Old phone" });
  const stale = () => [listed(B, "Phone messages"), listed(A)];

  it.each(["Phone messages", "phone  MESSAGES", "fixture/Phone messages"])("selects the Agent that has it now, by %j", async (word) => {
    const f = swapped();
    expect(await stop(f, word, stale(), { keep: true })).toMatchObject({ ok: true, agent: { id: A } });
    expect(asked(f, "agent_runtime.stop").map(({ body }) => body.agentId)).toEqual([A]);
    expect((await send(swapped(), word, stale())).to).toMatchObject({ id: A });
    expect(await read(swapped(), word, stale())).toMatchObject({ id: A });
    expect((await wait(swapped(), word, stale())).target).toMatchObject(sessionOf(A));
  });
});

describe("a word that is one Agent's handle and the name of another now", () => {
  // B was registered as `reviewer`, which stays its handle; A is named that.
  const f = () => machine({ [A]: "reviewer", [B]: "planner" });
  const agents = () => [listed(B, undefined, { name: "reviewer" }), listed(A)];

  it("is refused with the exact IDs, and nothing is stopped or removed", async () => {
    for (const options of [{ keep: true }, {}]) {
      const backend = f();
      const report = await stop(backend, "reviewer", agents(), options);
      expect(report).toMatchObject({ ok: false, error: { code: "run_selector_ambiguous" } });
      expect(report.error.candidates.map(({ agentId }) => agentId).sort()).toEqual([A, B]);
      expect(changes(backend)).toEqual([]);
    }
    const removal = f();
    const report = await collectAgentRemoval({ selector: "reviewer", registry: registryOf(agents()),
      requestBackend: removal.requestBackend, resolveBackend: async () => removal.backend });
    expect(report).toMatchObject({ ok: false, error: { code: "run_selector_ambiguous" } });
    expect(changes(removal)).toEqual([]);
  });

  it("is refused for a send, a read and a wait", async () => {
    expect((await send(f(), "reviewer", agents())).failures.join("\n")).toContain(`dure send ${A}`);
    await expect(read(f(), "reviewer", agents())).rejects.toThrow(`dure read ${B}`);
    expect((await wait(f(), "reviewer", agents())).error.message).toContain(`dure wait ${A}`);
  });
});

describe("an Agent without a Run record, renamed while the app was closed", () => {
  const renamed = () => machine({ [A]: "Phone messages" }, { ids: [A] });

  it("is found by its new name, by the commands that select a Run or an Agent", async () => {
    const f = renamed();
    const found = await resolveRunAgent({ selector: "Phone messages", registry: registryOf([listed(A)]),
      retry: (agentId) => ["runs", "show", agentId], backend: f.backend, requestBackend: f.requestBackend });
    expect(found.error).toBeUndefined();
    expect(found.agent).toMatchObject({ agentId: A, name: "Phone messages" });
  });

  it("takes a send, a read, a wait and a stop by its new name", async () => {
    const { failures, to } = await send(renamed(), "Phone messages", [listed(A)]);
    expect(failures).toEqual([]);
    expect(to).toMatchObject({ id: A });
    expect(await read(renamed(), "phone messages", [listed(A)])).toMatchObject({ id: A });
    expect((await wait(renamed(), "Phone messages", [listed(A)])).target).toMatchObject(sessionOf(A));
    expect(await stop(renamed(), "Phone messages", [listed(A)], { keep: true })).toMatchObject({ ok: true, agent: { id: A } });
  });
});

describe("what a selection asks its backend about names", () => {
  const stale = () => [listed(B, "reviewer"), listed(A)];
  const choose = (f, selector, agents, options = {}) => chooseLiveAgent({ selector, registry: registryOf(agents),
    retry: (agentId) => ["send", agentId], backendOf: async () => f.backend, requestBackend: f.requestBackend, ...options });

  it("asks nothing for an exact Agent ID or Session ID", async () => {
    const f = machine({ [A]: "reviewer", [B]: "planner" });
    const agents = stale();
    expect((await choose(f, B, agents)).agent).toBe(agents[0]);
    expect((await choose(f, sessionOf(B).sessionId, agents)).agent).toBe(agents[0]);
    expect((await stop(f, B, agents, { keep: true })).agent).toMatchObject({ id: B });
    await resolveRunAgent({ selector: A, registry: registryOf(agents), retry: (id) => ["runs", "show", id],
      backend: f.backend, requestBackend: f.requestBackend });
    // An ID the list does not have is one all the same.
    await resolveRunAgent({ selector: `agent-${hex("cccc3333")}`, registry: registryOf(agents), retry: (id) => ["runs", "show", id],
      backend: f.backend, requestBackend: f.requestBackend });
    expect(asked(f)).toEqual([]);
  });

  it("never asks a backend that predates kept names, and goes by the list", async () => {
    const f = machine({ [A]: "reviewer", [B]: "planner" }, { capabilities: ["agent_manager.v1"] });
    const agents = stale();
    expect((await choose(f, "reviewer", agents)).agent).toBe(agents[0]);
    expect(await stop(f, "reviewer", agents, { keep: true })).toMatchObject({ ok: true, agent: { id: B } });
    expect(asked(f)).toEqual([]);
  });

  it("goes by the list where the backend can't say, after one request", async () => {
    const f = machine({}, { answers: { [LINKS]: refusal("backend_busy") } });
    const agents = stale();
    expect((await choose(f, "reviewer", agents)).agent).toBe(agents[0]);
    expect(asked(f)).toHaveLength(1);
  });

  it("asks the backend that takes an unlisted word once the Agent that had the name has it no more", async () => {
    // B runs on a server and was renamed there; A, on this computer, has its name now.
    const local = machine({ [A]: "reviewer" }, { ids: [A] });
    const server = machine({ [B]: "planner" }, { ids: [B] });
    server.backend.profile = { ...server.backend.profile, id: "devbox", transport: { kind: "ssh" } };
    const far = listed(B, "reviewer");
    far.runtimeBinding = { ...far.runtimeBinding, source: "ssh", hostId: "host-1", backendProfileId: "devbox" };
    const requestBackend = (profile, request) => (profile.id === "devbox" ? server : local).requestBackend(profile, request);
    const choice = await chooseLiveAgent({ selector: "reviewer", registry: registryOf([far, listed(A)]),
      retry: (agentId) => ["send", agentId], requestBackend,
      backendOf: async (agent) => (agent?.runtimeBinding?.source === "ssh" ? server.backend : local.backend) });
    expect(choice.agent).toMatchObject({ id: A });
    expect(asked(server).map(({ body }) => body.agentIds)).toEqual([[B]]);
    expect(asked(local).map(({ body }) => body.agentIds)).toEqual([[A]]);
  });

  it("selects by the list while it asks, so a backend that does not answer adds no wait", async () => {
    const f = machine({});
    const agents = stale();
    let listRead;
    const recordsRead = new Promise((resolve) => { listRead = resolve; });
    // The names are refused only once the selection read the Run records.
    const requestBackend = async (profile, request) => {
      if (request.operation === "agent_spawn.list") listRead();
      if (request.operation === LINKS) {
        f.requests.push(request);
        await recordsRead;
        throw refusal("backend_busy");
      }
      return f.requestBackend(profile, request);
    };
    expect((await choose(f, "reviewer", agents, { requestBackend })).agent).toBe(agents[0]);
    expect(asked(f)).toHaveLength(1);
  });

  it("stops and removes nothing by a name its backend could not confirm", async () => {
    for (const act of [(f, agents) => stop(f, "reviewer", agents, { keep: true }), (f, agents) => stop(f, "reviewer", agents),
      (f, agents) => collectAgentRemoval({ selector: "reviewer", registry: registryOf(agents), requestBackend: f.requestBackend,
        resolveBackend: async () => f.backend })]) {
      const f = machine({}, { answers: { [LINKS]: refusal("backend_busy") } });
      const report = await act(f, stale());
      expect(report).toMatchObject({ ok: false, error: { code: "agent_list_incomplete" } });
      expect(report.error.message).toContain(B);
      expect(changes(f)).toEqual([]);
      expect(asked(f)).toHaveLength(1);
    }
  });

  it("asks for more than 128 Agents in as many requests as they need, within one deadline", async () => {
    const ids = Array.from({ length: 200 }, (_value, index) => `agent-${hex(index.toString(16).padStart(8, "0"))}`);
    const kept = Object.fromEntries(ids.map((id, index) => [id, `worker ${index}`]));
    const f = machine(kept, { ids });
    const deadlines = [];
    const names = await readAgentNames(f.backend, ids, { deadlineMs: 900,
      requestBackend: (profile, request, options) => { deadlines.push(options.deadlineMs); return f.requestBackend(profile, request); } });
    expect(asked(f).map(({ body }) => body.agentIds.length)).toEqual([128, 72]);
    expect([...names]).toEqual(ids.map((id) => [id, kept[id]]));
    expect(deadlines).toHaveLength(2);
    for (const deadlineMs of deadlines) expect(deadlineMs).toBeLessThanOrEqual(900);

    // The 200th Agent of the app's list is found by the name it has now.
    const g = machine(kept, { ids });
    const last = await chooseLiveAgent({ selector: "worker 199", registry: registryOf(ids.map((id) => listed(id))),
      retry: (agentId) => ["send", agentId], backendOf: async () => g.backend, requestBackend: g.requestBackend });
    expect(last.agent).toMatchObject({ id: ids[199] });
    expect(asked(g)).toHaveLength(2);
  });

  it("says nothing of any Agent when one of its requests fails", async () => {
    const ids = Array.from({ length: 200 }, (_value, index) => `agent-${hex(index.toString(16).padStart(8, "0"))}`);
    let count = 0;
    const f = machine({}, { ids, answers: { [LINKS]: () => (++count === 2 ? refusal("backend_busy") : { schemaVersion: 1, links: [], unread: [], names: {} }) } });
    expect(await readAgentNames(f.backend, ids, { requestBackend: f.requestBackend })).toBeNull();
  });
});

describe("the notice of live agents with one name", () => {
  const row = (id, name, givenName) => ({ backendProfileId: "one", liveness: { state: "alive" },
    clientProjection: { state: "current", agents: [{ id, name, ...(givenName === undefined ? {} : { givenName }) }] },
    runtime: { agentRuntimeState: { lifecycle: "running", activity: "waiting", attention: "none" } } });
  const backends = [{ backendProfileId: "one", inventoryComplete: true, observationComplete: true, aliveComplete: true }];
  const duplicates = (sessions) => liveAgentNames({ backends, sessions }).filter((group) => group.count > 1);

  it("is silent once one of two namesakes was renamed", () => {
    expect(duplicates([row("agent-a", "worker"), row("agent-b", "worker", "reviewer")])).toEqual([]);
  });

  it("names two Agents that were renamed to one name, with the name the table shows", () => {
    const groups = duplicates([row("agent-a", "worker-1", "Reviewer"), row("agent-b", "worker-2", "reviewer"),
      row("agent-c", "worker-3")]);
    expect(groups).toEqual([{ backendProfileId: "one", name: "Reviewer", count: 2, failedTurnCount: 0,
      agentIds: ["agent-a", "agent-b"], atLeast: false }]);
    expect(duplicateAgentLine(groups[0])).toBe('Backend one has 2 live agents named "Reviewer". 0 failed to start the last turn. ' +
      "To remove them: dure remove agent-a agent-b --backend one --yes");
  });
});

it("keeps a Run record's own check of a handle that another Agent is named", async () => {
  // A is unlisted and has a Run; the listed B is called its handle now.
  const f = machine({ [B]: "fix-login" }, { runs: [runOf({ agentId: A, name: "fix-login" })] });
  const report = await stop(f, "fix-login", [listed(B)], { keep: true });
  expect(report).toMatchObject({ ok: false, error: { code: "run_selector_ambiguous" } });
  expect(report.error.candidates.map(({ agentId }) => agentId).sort()).toEqual([A, B]);
});
