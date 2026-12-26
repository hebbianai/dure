// `dure ls` names each Agent as the backend that runs it keeps its name
// (#2690): after `dure runs rename`, also for an Agent whose name had been its
// ID, and while the app, whose list still has the earlier name, is closed.
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";
import { readAgentNames } from "../cli/lib/agent-name.mjs";
import { withAgentNames } from "../cli/lib/session-query-collector.mjs";
import { sessionTableRow } from "../cli/lib/session-table.mjs";
import { shortId } from "../cli/lib/short-id.mjs";
import { listen, localBackendServer, managedLocalCatalog } from "./fixtures/local-backend.mjs";
import {
  hmuxSession,
  hostGeneration,
  installHmuxStub,
  runSessionCliAsync,
  writeRegistry,
} from "./lib/dure-session-test-fixture.mjs";

const AGENTS = 11;
const NAMING = ["agent_manager.v1", "agent_name.v1"];
const AGENT_ID = "agent-0123456789abcdef0123456789abcdef";

const temporaryRoots = [];

afterEach(() => {
  for (const root of temporaryRoots.splice(0)) rmSync(root, { recursive: true, force: true });
});

/** An Agent of the app's list that nobody named there: its name is its ID. */
function unnamedAgent(id) {
  return {
    id, name: id, displayName: id, sessionId: "session-1", provider: "codex", worktree: "/repo",
    runtimeBinding: { runtime: "hmux_managed_v1", source: "local", hostId: "local", ...hostGeneration() },
  };
}

const rowOf = (stdout, sessionId) =>
  stdout.trim().split("\n").find((line) => line.startsWith(`${sessionId}\t`)).split("\t");

/** A Dure home with one live Session, the app's last list of `agents` and
 * this machine's backend, which declares `capabilities` and answers
 * `resultOf(request)`; then `dure ls` as text and as --json. */
async function listed(agents, capabilities, resultOf) {
  const root = mkdtempSync(join(tmpdir(), "dure-lsn-"));
  temporaryRoots.push(root);
  const hmux = installHmuxStub(root, [hmuxSession()]);
  writeRegistry(root, agents);
  const registry = readFileSync(join(root, "agents.json"), "utf8");
  const { profile, socketPath } = managedLocalCatalog(root, ["sessions.list", ...capabilities]);
  const backend = localBackendServer(profile, resultOf);
  await listen(backend.server, socketPath);
  try {
    const json = await runSessionCliAsync(root, hmux, ["ls", "--json"]);
    const jsonRequests = backend.requests.splice(0);
    const table = await runSessionCliAsync(root, hmux, ["ls"]);
    expect(json.status, `${json.stdout}\n${json.stderr}`).toBe(0);
    expect(table.status, `${table.stdout}\n${table.stderr}`).toBe(0);
    // The app owns its list; listing never writes it.
    expect(readFileSync(join(root, "agents.json"), "utf8")).toBe(registry);
    return { report: JSON.parse(json.stdout), table: table.stdout, requests: jsonRequests };
  } finally {
    await new Promise((resolve) => backend.server.close(resolve));
  }
}

describe("dure ls shows the name the backend keeps for an Agent (#2690)", () => {
  it("after a rename of an Agent whose name was its ID, while the app is closed", async () => {
    const { report, table, requests } = await listed([unnamedAgent(AGENT_ID)], NAMING, ({ operation }) =>
      operation === "agent_manager.links"
        ? { schemaVersion: 1, links: [], unread: [], names: { [AGENT_ID]: "Phone messages" } }
        : { schemaVersion: 1 });

    expect(report.sessions[0].clientProjection.agents[0]).toMatchObject({
      id: AGENT_ID, name: AGENT_ID, displayName: AGENT_ID, givenName: "Phone messages",
    });
    expect(rowOf(table, "session-1")[AGENTS]).toBe("Phone messages");
    // One request names every listed Agent; none is asked about alone.
    const asked = requests.filter((request) => request.operation === "agent_manager.links");
    expect(asked.map((request) => request.body)).toEqual([{ schemaVersion: 1, agentIds: [AGENT_ID] }]);
    expect(requests.map((request) => request.operation).sort()).toEqual(["agent_manager.links", "backend.release"]);
  });

  it("keeps the app's name for an Agent the backend keeps none for", async () => {
    const { report, table } = await listed([{ ...unnamedAgent(AGENT_ID), displayName: "worker" }], NAMING, ({ operation }) =>
      operation === "agent_manager.links"
        ? { schemaVersion: 1, links: [], unread: [], names: { [AGENT_ID]: null } }
        : { schemaVersion: 1 });

    expect(report.sessions[0].clientProjection.agents[0]).not.toHaveProperty("givenName");
    expect(rowOf(table, "session-1")[AGENTS]).toBe("worker");
  });

  it("never asks a backend that predates kept names", async () => {
    const { report, table, requests } = await listed([unnamedAgent(AGENT_ID)], ["agent_manager.v1"], () => ({ schemaVersion: 1 }));

    expect(report.sessions[0].clientProjection.agents[0]).not.toHaveProperty("givenName");
    expect(rowOf(table, "session-1")[AGENTS]).toBe(shortId(AGENT_ID));
    expect(requests.map((request) => request.operation)).toEqual(["backend.release"]);
  });
});

describe("the names a listing reads from its backend", () => {
  const profile = { id: "local", expected: { capabilities: NAMING } };
  const row = (sessionId, agents, more = {}) => ({
    sessionId, workspaceId: `w-${sessionId}`, provider: { id: "codex", pid: 1 },
    liveness: { state: "alive", observedAtMs: 1 }, recoveryWaits: [],
    clientProjection: { state: agents.length ? "current" : "absent", agents: agents.map((id) => ({ id, name: id })) },
    ...more,
  });
  const collectRows = (sessions, options) =>
    withAgentNames(async () => ({ kind: "dure.sessions.list", sessions }), { localBackend: { profile }, ...options });
  const answering = (names) => vi.fn(async () => ({ result: { schemaVersion: 1, links: [], unread: [], names } }));

  it("asks once for the Agents of every row, whichever list names them", async () => {
    const requestBackend = answering({ "agent-a": "Alpha", "agent-chat": "Chat", "agent-rest": "Rest", "agent-run": "Run" });
    const sessions = [
      row("one", ["agent-a", "agent-b"]),
      row("two", [], { chatRuntime: { agentId: "agent-chat", name: "chat-handle" } }),
      row("three", [], { liveness: { state: "exited", observedAtMs: 1 }, resting: { agentId: "agent-rest", name: null, sinceMs: 1 } }),
      row("four", [], { backendProjection: { state: "current", agents: [{ id: "agent-run", name: "run-handle" }] } }),
      row("five", ["agent-a"]),
    ];

    const report = await collectRows(sessions)({ requestBackend });

    expect(requestBackend).toHaveBeenCalledTimes(1);
    expect(requestBackend.mock.calls[0][1]).toMatchObject({
      operation: "agent_manager.links", requiredCapabilities: ["agent_manager.v1"],
      body: { schemaVersion: 1, agentIds: ["agent-a", "agent-b", "agent-chat", "agent-rest", "agent-run"] },
    });
    expect(report.sessions.map((session) => sessionTableRow(session).split("\t")[AGENTS]))
      .toEqual(["Alpha,agent-b", "Chat", "Rest", "Run", "Alpha"]);
    expect(report.sessions[1].chatRuntime).toEqual({ agentId: "agent-chat", name: "chat-handle", givenName: "Chat" });
    expect(report.sessions[2].resting.givenName).toBe("Rest");
    expect(report.sessions[3].backendProjection.agents[0]).toEqual({ id: "agent-run", name: "run-handle", givenName: "Run" });
  });

  it("names the one row of a show", async () => {
    const collect = withAgentNames(async () => ({ kind: "dure.sessions.show", session: row("one", ["agent-a"]) }));

    const report = await collect({ backend: { profile }, requestBackend: answering({ "agent-a": "Alpha" }) });

    expect(report.session.clientProjection.agents[0].givenName).toBe("Alpha");
  });

  it("asks the backend that owns the listing, and none for a listing without Agents or rows", async () => {
    const requestBackend = answering({ "agent-a": "Alpha" });
    const remote = { id: "remote-build", expected: { capabilities: NAMING } };

    await collectRows([row("one", ["agent-a"])])({ requestBackend, backend: { profile: remote } });
    await collectRows([row("one", [])])({ requestBackend });
    await withAgentNames(async () => ({ kind: "dure.sessions.error", error: { code: "x" } }), { localBackend: { profile } })({ requestBackend });

    expect(requestBackend.mock.calls.map(([asked]) => asked.id)).toEqual(["remote-build"]);
  });

  it("leaves the list as it is when the backend can't say", async () => {
    const sessions = [row("one", ["agent-a"])];
    const unchanged = async (query, options) => expect((await collectRows(sessions, options)(query)).sessions).toEqual(sessions);

    await unchanged({ requestBackend: vi.fn(async () => { throw new Error("unreachable"); }) });
    await unchanged({ requestBackend: answering(undefined) });
    await unchanged({ requestBackend: answering({ "agent-a": 7 }) });
    await unchanged({ requestBackend: answering({ "agent-elsewhere": "Other" }) });
    const never = vi.fn();
    await unchanged({ requestBackend: never, backend: { error: new Error("unresolved") } });
    await unchanged({ requestBackend: never, backend: { profile: { id: "old", expected: { capabilities: ["agent_manager.v1"] } } } });
    await unchanged({ requestBackend: never }, { localBackend: null });
    expect(never).not.toHaveBeenCalled();
  });

  it("waits no longer than the listing's own deadline", async () => {
    const requestBackend = answering({ "agent-a": "Alpha" });
    let now = 1_000;
    const clock = vi.spyOn(Date, "now").mockImplementation(() => now);
    try {
      const slow = (ms) => withAgentNames(async () => {
        now += ms;
        return { kind: "dure.sessions.list", sessions: [row("one", ["agent-a"])] };
      }, { localBackend: { profile } });

      // A listing that used its deadline up, as one whose backend doesn't
      // answer its other questions does, asks nothing more.
      const spent = await slow(500)({ requestBackend, deadlineMs: 500 });
      expect(requestBackend).not.toHaveBeenCalled();
      expect(spent.sessions[0].clientProjection.agents[0]).not.toHaveProperty("givenName");

      await slow(200)({ requestBackend, deadlineMs: 500 });
      expect(requestBackend.mock.calls[0][2]).toMatchObject({ deadlineMs: 300 });
    } finally {
      clock.mockRestore();
    }
  });

  it("asks about at most as many Agents as one request takes", async () => {
    const requestBackend = answering({});
    const ids = Array.from({ length: 200 }, (_, index) => `agent-${index}`);

    await readAgentNames({ profile }, [...ids, ids[0], "not an id"], { requestBackend });

    expect(requestBackend.mock.calls[0][1].body.agentIds).toEqual(ids.slice(0, 128));
  });
});
