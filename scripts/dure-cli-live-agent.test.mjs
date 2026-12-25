// A name, or an ID as `dure ls` prints it, finds the Agent that runs now (#4028):
// `worker` was moved to another account, so its Session is not the one its Run
// started in, and earlier Runs of that name have ended.
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";
import { unlistedReader } from "../cli/lib/read-command.mjs";
import { chooseListedAgent } from "../cli/lib/run-agent-selection.mjs";
import { runSendKeysCommand } from "../cli/lib/send-keys-command.mjs";
import { refusal, runOf, sendBackend } from "./fixtures/send-backend.mjs";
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
    const readSession = vi.fn((session) => async () => ({ text: session ? `screen of ${session.sessionId}` : "exact", notice: "" }));
    const reader = unlistedReader({ query, opts: { lines: 20 }, backend: f.backend, requestBackend: f.requestBackend,
      loadRegistry: () => ({ state: "absent", agents: [] }), readSession, mayBeSession: true, ...options });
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

  it("reads what names no Agent as an exact Session, and refuses it where only an Agent can be named", async () => {
    expect((await read("session-other", machine())).first.text).toBe("exact");
    await expect(read("session-other", machine(), { mayBeSession: false })).rejects.toMatchObject({ code: "run_not_found" });
  });

  it("names each Agent that runs, and the read that selects it, when several do", async () => {
    await expect(read("worker", machine({ gone: [endedSession(ENDED[0]).sessionId] }))).rejects.toThrow(
      ["2 Runs match worker. Retry with one of them:", `  worker\tqa\tstable`, `    dure read ${LIVE}`,
        `  worker\tqa\tstable`, `    dure read ${ENDED[1]}`, "No Agent was selected."].join("\n"));
  });
});

describe("an Agent of the app's list, for a command that needs a running one", () => {
  const choose = (agents, f, options = {}) => chooseListedAgent({ selector: "worker", registry: { state: "available", agents },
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
    writeFileSync(hmux, `#!${process.execPath}
import { appendFileSync } from 'node:fs';
const args = process.argv.slice(2);
appendFileSync(${JSON.stringify(calls)}, JSON.stringify(args) + '\\n');
const say = (value) => console.log(JSON.stringify(value));
if (args.includes('capabilities')) say({ schemaVersion: 1, capabilities: ['semantic_key_input_v1', 'bounded_session_catalog_query_v1'] });
else if (args.includes('list')) say({ schemaVersion: 1, complete: true, prioritizedItems: 0,
  sessions: [${JSON.stringify(row)}], truncation: { items: false, omittedCount: 0 } });
else if (args.includes('show')) {
  if (args.includes(${JSON.stringify(MOVED.sessionId)})) say(${JSON.stringify(row)}); else process.exitCode = 1;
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
