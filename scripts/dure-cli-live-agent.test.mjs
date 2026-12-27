// A name, or an ID as `dure ls` prints it, finds the Agent that runs now (#4028):
// `worker` was moved to another account, so its Session is not the one its Run
// started in, and earlier Runs of that name have ended.
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";
import { unlistedReader } from "../cli/lib/read-command.mjs";
import { chooseLiveAgent } from "../cli/lib/live-agent-choice.mjs";
import { sessionQueryTarget } from "../cli/lib/agent-terminal.mjs";
import { findUnlistedTarget } from "../cli/lib/send-unlisted-target.mjs";
import { shortId } from "../cli/lib/short-id.mjs";
import { runEnterCommand } from "../cli/lib/enter-command.mjs";
import { runSendKeysCommand } from "../cli/lib/send-keys-command.mjs";
import { collectWait, parseWaitArguments } from "../cli/lib/wait-command.mjs";
import { AGENT_SPAWN_CONVERSATION_OBSERVATION_CAPABILITY } from "../cli/lib/agent-spawn-query.mjs";
import { refusal, runOf, runtimeOf, sendBackend, sessionRow } from "./fixtures/send-backend.mjs";
import { hmuxSession } from "./lib/dure-session-test-fixture.mjs";

const hex = (head) => head.padEnd(32, "0");
const MOVED = { sessionId: `runtime-native-${hex("a2ef7206")}`, workspaceId: `workspace-${hex("78cc9aa4")}` };
const LIVE = `agent-${hex("78cc9aa4")}`;
const ENDED = [`agent-${hex("752df4b9")}`, `agent-${hex("9b80db71")}`];
const terminal = (session) => ({ interactionProfile: "native_cli", ...session });
const endedSession = (id) => ({ sessionId: `session-${id.slice(6)}`, workspaceId: `workspace-${id.slice(6)}` });
const ofId = (agentId, name = "worker") => runOf({ agentId, name, operationId: `spawn-${agentId.slice(6)}` });

const machine = (options = {}) => sendBackend({ capabilities: ["agent_spawn.list"],
  runs: [LIVE, ...ENDED].map((id) => ofId(id)),
  agents: { [LIVE]: terminal(MOVED), ...Object.fromEntries(ENDED.map((id) => [id, terminal(endedSession(id))])) },
  gone: ENDED.map((id) => endedSession(id).sessionId), ...options });

const listedAs = (id, session, rest = {}) => ({ id, name: "worker", project: "fixture", sessionId: session.sessionId,
  runtimeBinding: { runtime: "hmux_managed_v1", source: "local", hostId: "local", ...session }, ...rest });

const roots = [];
afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllEnvs();
  process.exitCode = undefined;
  for (const root of roots.splice(0)) rmSync(root, { recursive: true, force: true });
});

describe("dure read of an Agent the app's list does not have", () => {
  const read = async (query, f, options = {}) => {
    const readSession = vi.fn((session) => async () => ({ text: `screen of ${session.sessionId}`, notice: "" }));
    const reader = unlistedReader({ query, opts: { lines: 20 }, backend: f.backend, requestBackend: f.requestBackend,
      loadRegistry: () => ({ state: "absent", agents: [] }), readSession, findSession: async () => ({ sessionId: query }), ...options });
    return { first: await reader(), reader, readSession };
  };

  it.each([["its name", "worker"], ["its Agent ID", LIVE], ["the beginning of it", "78cc9aa4"]])(
    "reads the Session it was moved to, by %s", async (_case, query) => {
      const { first, reader, readSession } = await read(query, machine());
      expect(first.text).toBe(`screen of ${MOVED.sessionId}`);
      // A follow stays on it.
      await reader();
      expect(readSession).toHaveBeenCalledTimes(1);
    });

  it("reads what names no Agent as a Session, found once for a whole follow, and says so when it is none", async () => {
    const findSession = vi.fn(async () => ({ sessionId: "session-other" }));
    const { first, reader } = await read("session-other", machine(), { findSession, local: true });
    expect(first.text).toBe("screen of session-other");
    await reader();
    expect(findSession).toHaveBeenCalledTimes(1);
    await expect(read("session-other", machine(), { findSession })).rejects.toMatchObject({ code: "run_not_found" });
  });

  it("reads the Session an ID begins while the backend can't say whose it is, and no Session for a name", async () => {
    const findSession = vi.fn(async () => MOVED);
    const busy = () => machine({ answers: { "agent_spawn.list": refusal("backend_busy") } });
    expect((await read("a2ef7206", busy(), { findSession })).first.text).toBe(`screen of ${MOVED.sessionId}`);
    findSession.mockClear();
    await expect(read("worker", busy(), { findSession })).rejects.toThrow();
    expect(findSession).not.toHaveBeenCalled();
  });

  it("reads the Session an ID begins while its Agent changes and is bound to none", async () => {
    const f = machine({ answers: { "agent_runtime.projection.inspect": ({ body: { agentId } }) =>
      ({ ...runtimeOf(agentId, { ...terminal(MOVED), state: "restarting" }), stage: "admitted" }) } });
    const { first } = await read("78cc9aa4", f, { findSession: async () => MOVED });
    expect(first.text).toBe(`screen of ${MOVED.sessionId}`);
  });

  it("reads the running one of several the app's list has on the backend asked for", async () => {
    const agents = [listedAs(ENDED[0], endedSession(ENDED[0])), listedAs(LIVE, MOVED)];
    const { first } = await read("worker", machine(), { loadRegistry: () => ({ state: "available", agents }) });
    expect(first.text).toBe(`screen of ${MOVED.sessionId}`);
  });

  it.each([["whole", LIVE], ["short", "78cc9aa4"]])(
    "reads the conversation of a Chat agent that rests, by its %s Agent ID, and no Session of that ID", async (_case, query) => {
      const f = machine({ agents: { [LIVE]: { state: "closed" } } });
      const findSession = vi.fn(async () => ({ sessionId: query }));
      // The fixture's backend has no conversations: its refusal is the answer.
      const { error } = await read(query, f, { findSession, local: true }).then(() => ({}), (failed) => ({ error: failed }));
      expect(error).toBeInstanceOf(Error);
      expect(f.requests.at(-1).operation).toMatch(/conversation|timeline|chat/u);
    });

  it("says that the backend is busy for a whole Agent ID, and reads a whole Session ID", async () => {
    const busy = () => machine({ answers: { "agent_spawn.list": refusal("backend_busy") } });
    const same = (sessionId) => ({ local: true, findSession: async () => ({ sessionId }) });
    await expect(read(LIVE, busy(), same(LIVE))).rejects.toThrow(/busy|refused|rejected/u);
    expect((await read(MOVED.sessionId, busy(), same(MOVED.sessionId))).first.text).toBe(`screen of ${MOVED.sessionId}`);
  });

  it("keeps to the read's deadline and interruption while it looks", async () => {
    const f = machine();
    const asked = [];
    const { signal } = new AbortController();
    const reader = unlistedReader({ query: "worker", opts: { deadlineMs: "1000" }, backend: f.backend,
      loadRegistry: () => undefined, readSession: () => async () => ({ text: "", notice: "" }),
      requestBackend: (profile, request, options) => { asked.push(options); return f.requestBackend(profile, request); } });
    await reader(signal);
    expect(asked.length).toBeGreaterThan(3);
    for (const options of asked) expect(options).toMatchObject({ deadlineMs: 1000, signal });
  });

  it("names each Agent that runs, and the read that selects it, when several do", async () => {
    await expect(read("worker", machine({ gone: [endedSession(ENDED[0]).sessionId] }))).rejects.toThrow(
      ["2 Runs match worker. Retry with one of them:", `  worker\tqa\tstable`, `    dure read ${LIVE}`,
        `  worker\tqa\tstable`, `    dure read ${ENDED[1]}`, "No Agent was selected."].join("\n"));
  });
});

describe("an Agent of the app's list, for a command that needs a running one", () => {
  const choose = (agents, f, options = {}) => chooseLiveAgent({ selector: "worker", registry: { state: "available", agents },
    retry: (agentId) => ["read", agentId], backendOf: async () => f.backend, requestBackend: f.requestBackend, ...options });

  it("is the one of several listed Agents that runs", async () => {
    const agents = [listedAs(ENDED[0], endedSession(ENDED[0])), listedAs(LIVE, MOVED)];
    expect((await choose(agents, machine())).agent).toBe(agents[1]);
  });

  it("goes by the listed Session for Agents the backend has no runtime for", async () => {
    const agents = ["one", "two"].map((name) => listedAs(`agent-${name}`, { sessionId: `session-${name}`, workspaceId: "workspace-app" }));
    expect((await choose(agents, machine({ gone: ["session-one"] }))).agent).toBe(agents[1]);
    expect((await choose(agents, machine())).error.candidates).toHaveLength(2);
  });

  it("is none when the listed one has ended and its backend runs another of that name", async () => {
    expect(await choose([listedAs(ENDED[0], endedSession(ENDED[0]))], machine())).toEqual({});
  });

  it("is refused when the backend runs another of that name in the same project, and not in another project", async () => {
    const listed = [listedAs(LIVE, MOVED)];
    const both = (projectId) => machine({ gone: [endedSession(ENDED[1]).sessionId], agents: { [LIVE]: terminal(MOVED),
      [ENDED[0]]: { ...terminal(endedSession(ENDED[0])), projectId }, [ENDED[1]]: terminal(endedSession(ENDED[1])) } });
    const { error } = await choose(listed, both("qa"));
    expect(error.candidates.map(({ retry }) => retry)).toEqual([["read", LIVE], ["read", ENDED[0]]]);
    expect((await choose(listed, both("web"))).agent).toBe(listed[0]);
  });

  it("is none when several listed ones have ended and its backend runs another of that name", async () => {
    expect(await choose(ENDED.map((id) => listedAs(id, endedSession(id))), machine())).toEqual({});
  });

  it("is none when the listed one was stopped and its backend runs another of that name", async () => {
    const f = machine({ agents: { [LIVE]: terminal(MOVED), [ENDED[0]]: { state: "closed" }, [ENDED[1]]: { state: "closed" } } });
    expect(await choose([listedAs(ENDED[0], endedSession(ENDED[0]))], f)).toEqual({});
  });

  it("stays the listed one when nothing of the name runs, or only on a server", async () => {
    const listed = [listedAs(ENDED[0], endedSession(ENDED[0]))];
    const none = machine({ gone: [MOVED.sessionId, ...ENDED.map((id) => endedSession(id).sessionId)] });
    expect((await choose(listed, none)).agent).toBe(listed[0]);
    const f = machine();
    f.backend.profile.transport = { kind: "ssh" };
    f.backend.profile.id = "server";
    const onServer = [{ ...listed[0], runtimeBinding: { ...listed[0].runtimeBinding, source: "ssh", hostId: "server" } }];
    expect((await choose(onServer, f)).agent).toBe(onServer[0]);
  });

  it("chooses nothing with strict while one of the name can't be read", async () => {
    const agents = { [LIVE]: terminal(MOVED), [ENDED[1]]: { state: "closed" } };
    const f = machine({ answers: { "agent_runtime.projection.inspect": ({ body: { agentId } }) =>
      agentId === ENDED[0] ? refusal("backend_busy") : runtimeOf(agentId, agents[agentId]) } });
    const listed = [listedAs(LIVE, MOVED)];
    expect((await choose(listed, f)).agent).toBe(listed[0]);
    expect((await choose(listed, f, { strict: true })).error.candidates).toHaveLength(2);
  });

  it("chooses with strict no listed one that can't be read, while another of the name is known", async () => {
    const listed = ENDED.map((id) => listedAs(id, endedSession(id)));
    const f = (runs) => machine({ runs, answers: { "agent_runtime.projection.inspect": ({ body: { agentId } }) =>
      agentId === ENDED[1] ? refusal("backend_busy") : runtimeOf(agentId, terminal(agentId === LIVE ? MOVED : endedSession(agentId))) } });
    expect((await choose(listed, f(ENDED.map((id) => ofId(id))), { strict: true })).error.code).toBe("agent_list_incomplete");
    for (const strict of [true, false]) {
      expect((await choose(listed, f([LIVE, ...ENDED].map((id) => ofId(id))), { strict })).error.candidates.map(({ agentId }) => agentId))
        .toEqual(expect.arrayContaining([LIVE, ENDED[1]]));
    }
  });

  it("asks for each Session once, however many Agents are bound to it", async () => {
    const f = machine({ agents: { [LIVE]: terminal(MOVED), ...Object.fromEntries(ENDED.map((id) => [id, terminal(endedSession(ENDED[0]))])) } });
    expect((await choose([listedAs(LIVE, MOVED)], f)).agent.id).toBe(LIVE);
    expect(f.requests.find(({ operation }) => operation === "sessions.list").body.prioritized).toHaveLength(2);
  });

  it("is refused beside a listed one whose backend can't be asked, rather than dropping that one", async () => {
    const f = machine({ runs: [ofId(LIVE)] });
    const agents = [listedAs(LIVE, MOVED), listedAs(ENDED[0], endedSession(ENDED[0]))];
    const backendOf = async (agent) => (agent.id === LIVE ? f.backend : { error: new Error("no profile") });
    for (const strict of [true, false]) {
      expect((await choose(agents, f, { backendOf, strict })).error.candidates).toHaveLength(2);
    }
  });

  it("is refused among several listed that don't run for a command that takes only listed ones", async () => {
    const ended = ENDED.map((id) => listedAs(id, endedSession(id)));
    expect((await choose(ended, machine(), { listedOnly: true })).error.candidates).toHaveLength(2);
    const f = machine();
    expect((await choose([ended[0]], f, { listedOnly: true })).agent).toBe(ended[0]);
    expect(f.requests).toEqual([]);
  });

  it("is none on a server too, for a command that reaches unlisted Agents there", async () => {
    const f = machine();
    f.backend.profile.transport = { kind: "ssh" };
    f.backend.profile.id = "server";
    const agent = listedAs(ENDED[0], endedSession(ENDED[0]));
    agent.runtimeBinding = { ...agent.runtimeBinding, source: "ssh", hostId: "server" };
    expect(await choose([agent], f, { reaches: () => true })).toEqual({});
  });

  it("stays the listed one for project/name when the one that runs is in another project", async () => {
    const listed = [listedAs(ENDED[0], endedSession(ENDED[0]))];
    const f = (projectId) => machine({ runs: [ofId(LIVE)],
      agents: { [LIVE]: { ...terminal(MOVED), projectId }, [ENDED[0]]: terminal(endedSession(ENDED[0])) } });
    expect((await choose(listed, f("web"), { selector: "fixture/worker" })).agent).toBe(listed[0]);
    expect(await choose(listed, f("qa"), { selector: "fixture/worker" })).toEqual({});
  });

  it("asks nothing of the runtime of the only one of its name", async () => {
    const f = machine({ runs: [ofId(LIVE)] });
    expect((await choose([listedAs(LIVE, MOVED)], f)).agent.id).toBe(LIVE);
    expect(f.operations()).toEqual(["agent_spawn.list"]);
  });

  it("is the listed one where its backend can't say", async () => {
    const listed = [listedAs(LIVE, MOVED)];
    const f = machine({ answers: { "agent_spawn.list": refusal("backend_busy") } });
    expect((await choose(listed, f)).agent).toBe(listed[0]);
  });
});

describe("dure send-keys", () => {
  async function sendKeys(target, f = machine(), registry = undefined) {
    const root = mkdtempSync(join(tmpdir(), "dure-live-agent-"));
    roots.push(root);
    const hmux = join(root, "hmux");
    const calls = join(root, "calls.jsonl");
    writeFileSync(calls, "");
    const row = hmuxSession(1, { session_id: MOVED.sessionId, workspace_id: MOVED.workspaceId, provider_id: "claude" });
    const started = hmuxSession(2, { session_id: `session-${hex("78cc9aa4")}`, workspace_id: MOVED.workspaceId, health: "exited",
      lifecycle: "exited", manifestLifecycle: "exited", effectiveLifecycle: "exited" });
    writeFileSync(hmux, `#!${process.execPath}
import { appendFileSync } from 'node:fs';
const args = process.argv.slice(2);
appendFileSync(${JSON.stringify(calls)}, JSON.stringify(args) + '\\n');
const say = (value) => console.log(JSON.stringify(value));
if (args.includes('capabilities')) say({ schemaVersion: 1, capabilities: ['semantic_key_input_v1', 'bounded_session_catalog_query_v1'] });
else if (args.includes('list')) say({ schemaVersion: 1, complete: true, prioritizedItems: 0,
  sessions: [${JSON.stringify(row)}, ${JSON.stringify(started)}], truncation: { items: false, omittedCount: 0 } });
else if (args.includes('show')) {
  if (args.includes(${JSON.stringify(MOVED.sessionId)})) say(${JSON.stringify(row)}); else process.exitCode = 1;
} else if (!args.includes(${JSON.stringify(MOVED.sessionId)})) {
  say({ schemaVersion: 1, ok: false, error: { code: 'hmux_session_exited', message: 'exited', deliveryState: 'not_written' } });
  process.exitCode = 1;
} else say({ schemaVersion: 1, ok: true, sessionId: ${JSON.stringify(MOVED.sessionId)}, workspaceId: ${JSON.stringify(MOVED.workspaceId)},
  receipt: { terminalEpoch: 'terminal-1', keys: [{ recordId: '11', state: 'written_to_pty' }] } });
`, { mode: 0o700 });
    vi.stubEnv("DURE_HMUX_BIN", hmux);
    vi.stubEnv("DURE_BACKEND_PROFILE", "");
    let printed = "";
    vi.spyOn(process.stdout, "write").mockImplementation((text) => { printed += text; return true; });
    vi.spyOn(process.stderr, "write").mockReturnValue(true);
    await runSendKeysCommand([target, "Escape", "--json"], { loadRegistry: () => registry, hmuxCommand: () => hmux, channel: "stable",
      resolveBackend: async () => f.backend, requestBackend: f.requestBackend });
    const inputs = readFileSync(calls, "utf8").trim().split("\n").filter(Boolean).map((line) => JSON.parse(line))
      .filter((args) => args.includes("command-input"));
    return { report: JSON.parse(printed), inputs };
  }

  it.each([["name", "worker"], ["Agent ID", LIVE], ["short Agent ID", "78cc9aa4"], ["short Session ID", "a2ef7206"],
    ["Session ID", MOVED.sessionId]])("reaches the moved Agent by its %s, without --workspace", async (_case, target) => {
    const { report, inputs } = await sendKeys(target);
    expect(report, JSON.stringify(report)).toMatchObject({ ok: true, target: MOVED });
    expect(inputs).toHaveLength(1);
    expect(inputs[0]).toEqual(expect.arrayContaining(["--target", MOVED.sessionId, "--workspace", MOVED.workspaceId, "--key", "Escape"]));
  });

  // The Run's agent, first Session and workspace share their random part, and
  // the first Session stays listed after the move.
  it("reaches a moved Agent the app lists by its short Agent ID, not the Session its Run started in", async () => {
    const fence = { runnerPrincipal: "runner", runnerInstance: "runner-1", channelEpoch: "7", hostInstanceId: "host-1", terminalEpoch: "terminal-1" };
    const agent = listedAs(LIVE, MOVED);
    agent.runtimeBinding.stopFence = fence;
    const { report } = await sendKeys("78cc9aa4", machine(), { state: "available", agents: [agent] });
    expect(report).toMatchObject({ ok: true, target: { agentId: LIVE, ...MOVED } });
    expect((await sendKeys("78cc9aa4")).report).toMatchObject({ ok: true, target: { agentId: LIVE, ...MOVED } });
  });

  it("follows a listed Agent whose entry still names the Session it was moved from", async () => {
    const agent = listedAs(LIVE, endedSession(LIVE));
    agent.runtimeBinding.stopFence = { runnerPrincipal: "runner", runnerInstance: "runner-1", channelEpoch: "7", hostInstanceId: "host-1", terminalEpoch: "terminal-1" };
    const { report, inputs } = await sendKeys("worker", machine(), { state: "available", agents: [agent] });
    expect(report, JSON.stringify(report)).toMatchObject({ ok: true, target: { agentId: LIVE, ...MOVED } });
    // The Session that had exited took nothing.
    expect(inputs.map((args) => args[args.indexOf("--target") + 1])).toEqual([endedSession(LIVE).sessionId, MOVED.sessionId]);
  });

  it("writes to a whole Session ID without asking the backend", async () => {
    const f = machine({ answers: { "agent_spawn.list": refusal("backend_busy") } });
    expect((await sendKeys(MOVED.sessionId, f)).report.ok).toBe(true);
    expect(f.requests).toEqual([]);
  });

  it("says why when the backend can't say where a name runs, and it is no Session", async () => {
    const { report, inputs } = await sendKeys("worker", machine({ answers: { "agent_spawn.list": refusal("backend_busy") } }));
    expect(report.error).toMatchObject({ code: "target_unavailable", deliveryState: "not_written",
      message: expect.stringContaining("Could not ask the backend where worker runs") });
    expect(inputs).toEqual([]);
  });

  it("writes nothing when several Agents of the name run", async () => {
    const { report, inputs } = await sendKeys("worker", machine({ gone: [] }));
    expect(report.error).toMatchObject({ code: "target_not_unique", deliveryState: "not_written" });
    expect(report.error.message).toContain(`dure send-keys ${LIVE} Escape`);
    expect(inputs).toEqual([]);
  });

  it("writes nothing to a Chat agent, whose terminal does not feed its conversation", async () => {
    const f = machine({ runs: [ofId(LIVE, "chatty")], agents: { [LIVE]: { interactionProfile: "structured_protocol" } } });
    const { report, inputs } = await sendKeys("chatty", f);
    expect(report.error.code).toBe("unsupported_target");
    expect(inputs).toEqual([]);
  });
});

const PLAIN = [["its name", "worker"], ["project/name", "fixture/worker"], ["its Agent ID", LIVE], ["its short Agent ID", "78cc9aa4"]];
/** A backend's answer to a listing: `sessions`, all of them. */
const listing = (...sessions) => () => ({ schemaVersion: 1, complete: true,
  sessions: sessions.map(({ sessionId, workspaceId }) => sessionRow(sessionId, workspaceId)) });

const named = (options = {}) => machine({ projects: { qa: "fixture" }, ...options });

describe("dure send to a Session as dure ls prints it", () => {
  const find = (word, f, opts = {}) => findUnlistedTarget(word, opts, { backend: f.backend, requestBackend: f.requestBackend, environment: {} });

  it("reaches the Agent an account move put in it, as that Agent takes input", async () => {
    const f = named({ answers: { "sessions.list": listing(MOVED) }, owners: { [MOVED.sessionId]: [LIVE] } });
    expect(await find(shortId(MOVED.sessionId), f)).toMatchObject({ agent: { id: LIVE, runtimeBinding: MOVED } });
  });

  it("writes to the whole Session where no Agent runs in it", async () => {
    const other = { sessionId: `session-${hex("5d1c0a7e")}`, workspaceId: MOVED.workspaceId };
    const f = named({ answers: { "sessions.list": listing(MOVED, other) } });
    // Without `notAgent`, which would let the message go to an agent of that ID on a linked computer.
    expect(await find(shortId(other.sessionId), f)).toEqual({ agent: other.sessionId });
    expect(await find("0badcafe", f)).toMatchObject({ agent: "0badcafe", notAgent: expect.any(String) });
  });

  it("sends nothing while the Sessions can't be listed", async () => {
    const f = named({ answers: { "sessions.list": () => refusal("backend_busy") } });
    const { refusal: refused } = await find("5d1c0a7e", f);
    expect(refused).toMatchObject({ code: "dure_send_target_unreadable", message: expect.stringContaining("Nothing was sent.") });
  });

  it("refuses a beginning several Sessions have", async () => {
    const twin = { sessionId: `session-${"a2ef7206".padEnd(32, "1")}`, workspaceId: MOVED.workspaceId };
    const f = named({ answers: { "sessions.list": listing(MOVED, twin) } });
    const { refusal: refused } = await find("a2ef7206", f);
    expect(refused).toMatchObject({ code: "dure_send_target_ambiguous", message: expect.stringContaining(twin.sessionId) });
    expect(refused.message).toMatch(/Nothing was sent\.$/u);
  });
});

describe("dure enter", () => {
  async function enter(target, f = named(), agents = []) {
    vi.spyOn(process.stdout, "write").mockReturnValue(true);
    vi.spyOn(process.stderr, "write").mockReturnValue(true);
    const failures = [];
    const sendExactSession = vi.fn(async () => ({ receipt: {} }));
    const send = vi.fn(async () => ({ receipt: {} }));
    await runEnterCommand([target], { parseOptions: (args) => ({ rest: args }), loadRegistry: () => ({ state: "available", agents }),
      send, sendExactSession, targetBackend: async () => f.backend, requestBackend: f.requestBackend, environment: {},
      findSuccessor: async () => null, fail: (message) => { failures.push(message); } });
    return { failures, send, wrote: sendExactSession.mock.calls.map(([sessionId, text, { workspace, enter: enters }]) => [sessionId, text, workspace, enters]) };
  }

  it.each(PLAIN)("reaches a moved Agent the app does not list by %s", async (_case, target) => {
    const { failures, wrote } = await enter(target);
    expect(failures).toEqual([]);
    expect(wrote).toEqual([[MOVED.sessionId, "", MOVED.workspaceId, true]]);
  });

  it("goes to a whole Session ID as it is", async () => {
    expect((await enter(MOVED.sessionId)).wrote).toEqual([[MOVED.sessionId, "", undefined, true]]);
  });

  it("goes to the one Agent of the name the app lists while its backend can't be asked", async () => {
    const unread = named();
    unread.backend = { error: new Error("no profile") };
    const { failures, send } = await enter("worker", unread, [listedAs(LIVE, MOVED)]);
    expect(failures).toEqual([]);
    expect(send).toHaveBeenCalledTimes(1);
  });

  it("goes to the running one of several the app lists", async () => {
    const agents = [listedAs(ENDED[0], endedSession(ENDED[0])), listedAs(LIVE, MOVED)];
    const { send, wrote } = await enter("worker", named(), agents);
    expect(send.mock.calls.map(([, agent]) => agent.id)).toEqual([LIVE]);
    expect(wrote).toEqual([]);
  });

  it("writes nothing when several Agents of the name run", async () => {
    const { failures, wrote } = await enter("worker", named({ gone: [] }));
    expect(failures[0]).toContain(`dure enter ${LIVE}`);
    expect(wrote).toEqual([]);
  });
});

describe("dure inspect", () => {
  const target = (word, f = named(), { agents = [], backend = null } = {}) => sessionQueryTarget({ rest: ["show", word], ...(backend ? { backendSpecified: true } : {}) },
    { registry: { state: "available", agents }, backend, resolveBackend: async () => f.backend, requestBackend: f.requestBackend,
      fail: (message) => { throw new Error(message); } });
  const shown = { rest: ["show", MOVED.sessionId], workspace: MOVED.workspaceId };

  it.each(PLAIN)("shows the Session a moved Agent runs in now, by %s", async (_case, word) => {
    expect(await target(word)).toMatchObject(shown);
    const f = named();
    expect(await target(word, f, { backend: f.backend })).toMatchObject(shown);
  });

  it("follows a listed Agent whose entry still names the Session it was moved from", async () => {
    const agents = [listedAs(LIVE, endedSession(LIVE))];
    expect(await target("worker", named(), { agents })).toMatchObject(shown);
    // Also one no Run started, on a backend named for the read.
    const f = named({ runs: [] });
    expect(await target("worker", f, { agents, backend: f.backend })).toMatchObject(shown);
  });

  it("shows the Session of an Agent that ended by its ID, as dure ls prints it", async () => {
    const ended = endedSession(ENDED[0]);
    const agents = { [ENDED[0]]: { state: "closed" } };
    const f = named({ agents, answers: { "sessions.list": listing(MOVED, ended) } });
    expect(await target(shortId(ended.sessionId), f, { backend: f.backend }))
      .toMatchObject({ rest: ["show", ended.sessionId], workspace: ended.workspaceId });
    // One whose Session is gone is said to have ended.
    const gone = named({ agents, answers: { "sessions.list": listing(MOVED) } });
    await expect(target(shortId(ended.sessionId), gone, { backend: gone.backend })).rejects.toThrow("runs in no terminal");
  });

  it("asks within the read's own deadline, and refuses in JSON when asked for JSON", async () => {
    const f = named({ gone: [] });
    const asked = [];
    let printed = "";
    vi.spyOn(process.stdout, "write").mockImplementation((text) => { printed += text; return true; });
    await expect(sessionQueryTarget({ rest: ["show", "worker"], json: true }, { registry: { state: "available", agents: [] }, backend: null,
      deadlineMs: 700, resolveBackend: async () => f.backend, fail: () => { throw new Error("printed as text"); },
      requestBackend: (profile, request, options) => { asked.push(options.deadlineMs); return f.requestBackend(profile, request); },
    })).rejects.toMatchObject({ exitCode: 2 });
    expect(JSON.parse(printed)).toMatchObject({ kind: "dure.sessions.error", error: { code: "target_not_unique", message: expect.stringContaining(LIVE) } });
    expect(new Set(asked)).toEqual(new Set([700]));
  });

  it("says which backend shows an Agent listed on a server", async () => {
    const agent = listedAs("agent-far", MOVED);
    agent.runtimeBinding = { ...agent.runtimeBinding, source: "ssh", hostId: "host-1", backendProfileId: "server" };
    await expect(target("agent-far", named(), { agents: [agent] })).rejects.toThrow("dure inspect agent-far --backend server");
  });

  it("refuses a name several running Agents share, and an Agent in no terminal", async () => {
    await expect(target("worker", named({ gone: [] }))).rejects.toThrow(`dure inspect ${LIVE}`);
    await expect(target(LIVE, named({ agents: { [LIVE]: { interactionProfile: "structured_protocol" } } }))).rejects.toThrow("runs in no terminal");
  });
});

describe("dure wait", () => {
  const wait = async (word, f = named(), agents = undefined, { args = [], ...adapters } = {}) => {
    f.backend.profile.expected.capabilities.push(AGENT_SPAWN_CONVERSATION_OBSERVATION_CAPABILITY);
    const asked = [];
    const report = await collectWait(parseWaitArguments([word, "--timeout", "0", ...args]), {
      registry: agents ? { state: "available", agents } : undefined, runBackend: async () => f.backend, agentBackend: async () => f.backend,
      requestBackend: f.requestBackend, environment: {}, observeRun: async () => null, findChatAgent: async () => ({ agentId: null }),
      listRuns: async ({ selector, cursor }) => ({ page: (await f.requestBackend(null, { operation: "agent_spawn.list",
        body: { ...(selector ? { selector } : {}), ...(cursor ? { after: cursor } : {}) } })).result }),
      querySession: async (query) => {
        asked.push(query);
        return query.action === "list" ? { kind: "dure.sessions.list", inventoryComplete: true, truncation: {}, sessions: [MOVED] }
          : { error: { code: "fixture_stops_here" } };
      }, ...adapters });
    return { report, asked };
  };

  it.each(PLAIN)("waits for the Session a moved Agent runs in now, by %s", async (_case, word) => {
    expect((await wait(word)).report.target).toMatchObject(MOVED);
  });

  it("waits for a Session by the beginning of its ID alone", async () => {
    expect((await wait("a2ef7206")).report.target).toMatchObject(MOVED);
  });

  it("follows a listed Agent whose entry still names the Session it was moved from", async () => {
    expect((await wait("worker", named(), [listedAs(LIVE, endedSession(LIVE))])).report.target).toMatchObject(MOVED);
  });

  it("looks a name up within its own deadline and until it is interrupted", async () => {
    const f = named();
    const asked = [];
    const { signal } = new AbortController();
    await wait("worker", f, [listedAs(LIVE, MOVED)], { args: ["--deadline-ms", "300"], signal,
      requestBackend: (profile, request, options) => { asked.push(options); return f.requestBackend(profile, request); } });
    expect(asked.length).toBeGreaterThan(2);
    for (const options of asked) expect(options).toMatchObject({ deadlineMs: 300, signal });
  });

  it("--children reads those of the running Agent of a name, listed or not", async () => {
    const parents = async (agents) => {
      const { report } = await wait("worker", named(), agents, { args: ["--children", "any"],
        readChildren: async () => ({ error: { code: "fixture_stops_here" } }) });
      return report.target.parent;
    };
    expect(await parents()).toMatchObject(MOVED);
    expect(await parents([listedAs(ENDED[0], endedSession(ENDED[0])), listedAs(LIVE, MOVED)])).toMatchObject(MOVED);
  });

  it("refuses a name several running Agents share", async () => {
    expect((await wait("worker", named({ gone: [] }))).report.error).toMatchObject({ code: "wait_arguments_invalid",
      message: expect.stringContaining(`dure wait ${LIVE}`) });
  });

  const old = { ...ofId(ENDED[0]), ...endedSession(ENDED[0]), createdAtMs: 1000, updatedAtMs: 9000 };
  const current = { ...ofId(LIVE), ...MOVED, createdAtMs: 2000, updatedAtMs: 2000 };
  const closed = (entry, closedBy) => ({ ...runtimeOf(entry.agentId, { state: "closed" }), closedBy });
  const removed = closed(old, "agent_removal");
  const running = runtimeOf(LIVE, terminal(MOVED));
  const reused = (before, after, runs = [old, current]) => named({ runs, gone: [], answers: {
    "agent_runtime.projection.inspect": ({ body: { agentId } }) => agentId === old.agentId ? before : after,
  } });

  it.each([
    ["removed", removed],
    ["stopped and kept", closed(old, "runtime_stop")],
    ["closed without a reason", closed(old)],
    ["unmanaged", runtimeOf(old.agentId)],
  ])("selects the running Agent in another workspace when the old one is %s", async (_case, before) => {
    for (const word of ["worker", "fixture/worker"]) {
      const { report } = await wait(word, reused(before, running));
      expect(report.target).toEqual(MOVED);
      expect(report.error.code).toBe("fixture_stops_here");
    }
  });

  it("selects the running Agent in another workspace when the old Session exited", async () => {
    const f = named({ runs: [old, current], gone: [old.sessionId] });
    expect((await wait("worker", f)).report.target).toEqual(MOVED);
    expect(f.operations().filter((op) => op === "sessions.list")).toHaveLength(1);
  });

  it("selects the running Agent in the caller's project across workspaces", async () => {
    const f = named({ runs: [{ ...old, projectId: "web" }, current], gone: [], agents: {
      [old.agentId]: { ...terminal(old), projectId: "web" }, [LIVE]: terminal(MOVED),
      "agent-lead": terminal({ sessionId: "session-lead", workspaceId: "workspace-lead", projectId: "qa" }),
    } });
    const { report } = await wait("worker", f, undefined, { environment: { DURE_AGENT_ID: "agent-lead" } });
    expect(report.target).toEqual(MOVED);
  });

  it.each(["worker", old.agentId, old.operationId])("keeps the recorded outcome for a removed Agent selected by %s", async (word) => {
    const observeRun = vi.fn(async () => ({ state: "stopped" }));
    const f = reused(removed, running, word === "worker" ? [old] : [old, { ...current, givenName: word }]);
    const { report } = await wait(word, f, undefined, { observeRun });
    expect(report).toMatchObject({ apiVersion: "dure.wait/v1", state: "unknown", exitCode: 2,
      target: { agentId: old.agentId, operationId: old.operationId }, error: { code: "wait_response_exited" } });
    expect(observeRun.mock.calls.map(([query]) => query.operationId)).toEqual([old.operationId, old.operationId]);
  });

  it("keeps distinct removed results addressable by ID and dates each by launch, not last update", async () => {
    const { report, asked } = await wait("worker", reused(removed, closed(current, "agent_removal")));
    expect(asked).toEqual([]);
    expect(JSON.parse(JSON.stringify(report))).toEqual({ apiVersion: "dure.wait/v1", subject: "response", state: "unknown",
      backendId: "local", durationMs: expect.any(Number), exitCode: 2, target: { sessionId: "worker" }, observation: null,
      error: { code: "wait_arguments_invalid", message: [
        "2 Runs match worker. Retry with one of them:",
        "  worker\tqa\tremoved\tstarted 1970-01-01T00:00:01.000Z", `    dure wait ${old.agentId}`,
        "  worker\tqa\tremoved\tstarted 1970-01-01T00:00:02.000Z", `    dure wait ${LIVE}`,
        "No Agent was selected.",
      ].join("\n") } });
  });

  it("shows stopped and ended separately using the close reasons already read", async () => {
    const f = reused(closed(old, "runtime_stop"), closed(current));
    const { report, asked } = await wait("worker", f);
    expect(asked).toEqual([]);
    expect(report.error.message).toContain(`\tstopped\tstarted 1970-01-01T00:00:01.000Z\n    dure wait ${old.agentId}`);
    expect(report.error.message).toContain(`\tended\tstarted 1970-01-01T00:00:02.000Z\n    dure wait ${LIVE}`);
    expect(f.operations()).toEqual(["agent_spawn.list", "agent_runtime.projection.inspect", "agent_runtime.projection.inspect"]);
  });

  it("shows both running Agents with their Run starts, with or without the app's list", async () => {
    for (const agents of [undefined, [listedAs(LIVE, MOVED)], [listedAs(LIVE, MOVED), listedAs(old.agentId, old)]]) {
      const f = reused(runtimeOf(old.agentId, terminal(old)), running);
      const { report, asked } = await wait("worker", f, agents);
      expect(asked).toEqual([]);
      expect(report).toMatchObject({ exitCode: 2, error: { code: "wait_arguments_invalid" } });
      expect(report.error.message).toContain(`\trunning\tstarted 1970-01-01T00:00:01.000Z\n    dure wait ${old.agentId}`);
      expect(report.error.message).toContain(`\trunning\tstarted 1970-01-01T00:00:02.000Z\n    dure wait ${LIVE}`);
      expect(f.operations().filter((op) => op === "agent_runtime.projection.inspect")).toHaveLength(2);
    }
  });

  it("--children dates listed parents from the runtime when there is no Run record", async () => {
    const before = runtimeOf(old.agentId, terminal(old));
    before.projectionContext.lastStart = { atMs: 3000, cause: "restart" };
    const f = reused(before, running, []);
    const { report } = await wait("worker", f, [listedAs(old.agentId, old), listedAs(LIVE, MOVED)], {
      args: ["--children", "any"],
    });
    expect(report.error.code).toBe("wait_arguments_invalid");
    expect(report.error.message).toContain(`\trunning\tstarted 1970-01-01T00:00:03.000Z\n    dure wait --children any ${old.agentId}`);
    expect(report.error.message).toContain(`\trunning\tstarted unknown\n    dure wait --children any ${LIVE}`);
    expect(f.operations().filter((op) => op === "agent_runtime.projection.inspect")).toHaveLength(2);
  });

  it("shows unknown states on a partial page without inspecting any Agent", async () => {
    const f = reused(removed, running);
    const { report } = await wait("worker", f, undefined, { backend: f.backend, args: ["--backend", "local"],
      listRuns: async () => ({ page: { runs: [old, current], nextCursor: current.operationId } }) });
    expect(report.error.code).toBe("wait_arguments_invalid");
    expect(report.error.message).toBe([
      "More than 2 Runs match worker. Retry with one of them:",
      "  worker\tqa\tunknown\tstarted 1970-01-01T00:00:01.000Z", `    dure wait ${old.agentId}`,
      "  worker\tqa\tunknown\tstarted 1970-01-01T00:00:02.000Z", `    dure wait ${LIVE}`,
      "No Agent was selected.",
    ].join("\n"));
    expect(f.operations()).toEqual([]);
  });

  it("dates both Runs an ID begins without inspecting them", async () => {
    const other = { ...old, agentId: `agent-${hex("78cc9aff")}`, operationId: `spawn-${hex("78cc9aff")}` };
    const f = named({ runs: [other, current] });
    const { report } = await wait("78cc9a", f);
    expect(report.error.code).toBe("wait_arguments_invalid");
    expect(report.error.message).toContain(`\tunknown\tstarted 1970-01-01T00:00:01.000Z\n    dure wait ${other.agentId}`);
    expect(report.error.message).toContain(`\tunknown\tstarted 1970-01-01T00:00:02.000Z\n    dure wait ${LIVE}`);
    expect(f.operations()).not.toContain("agent_runtime.projection.inspect");
  });

  it("refuses a handle and name clash when both Agents run", async () => {
    const f = reused(runtimeOf(old.agentId, terminal(old)), running, [old, { ...current, name: "worker-2", givenName: "worker" }]);
    const { report } = await wait("worker", f);
    expect(report.error.message).toContain("worker is the handle of one and the name of another");
    expect(report.error.message).toContain("worker (handle worker-2)\tqa\trunning\tstarted 1970-01-01T00:00:02.000Z");
  });

  it.each(["worker", "fixture/worker"])("dates the candidates when an Agent for %s cannot be checked", async (word) => {
    const { report } = await wait(word, reused(refusal("backend_busy"), running));
    expect(report.error.code).toBe("wait_arguments_invalid");
    expect(report.error.message).toContain(`\tunknown\tstarted 1970-01-01T00:00:01.000Z\n    dure wait ${old.agentId}`);
    expect(report.error.message).toContain(`\trunning\tstarted 1970-01-01T00:00:02.000Z\n    dure wait ${LIVE}`);
  });

  it("keeps the exact Session of a removed Agent when its name is reused", async () => {
    const { report, asked } = await wait(old.sessionId, reused(removed, running), undefined,
      { args: ["--workspace", old.workspaceId] });
    expect(report.target).toEqual({ sessionId: old.sessionId, workspaceId: old.workspaceId });
    expect(asked).toHaveLength(1);
    expect(asked[0].sessionId).toBe(old.sessionId);
  });

  it("keeps a running Agent on another backend in the choice", async () => {
    const remote = listedAs(old.agentId, old);
    remote.runtimeBinding = { ...remote.runtimeBinding, source: "ssh", backendProfileId: "server" };
    const local = reused(removed, running, [current]);
    const server = reused(runtimeOf(old.agentId, terminal(old)), running, [old]);
    server.backend.profile = { ...server.backend.profile, id: "server", transport: { kind: "ssh" } };
    const { report } = await wait("worker", local, [remote, listedAs(LIVE, MOVED)], {
      agentBackend: async (agent) => agent === remote ? server.backend : local.backend,
      requestBackend: (profile, request) => (profile.id === "server" ? server : local).requestBackend(profile, request),
    });
    expect(report.error.code).toBe("wait_arguments_invalid");
    expect(report.error.message).toContain(`dure wait ${old.agentId} --backend server`);
    expect(report.error.message).toContain(`dure wait ${LIVE}`);
  });
});
