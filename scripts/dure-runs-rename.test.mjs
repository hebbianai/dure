import { describe, expect, it, vi } from "vitest";
import { BackendTransportError } from "../cli/lib/backend-transport.mjs";
import { collectRunsCommand, formatRunsCommand, parseRunsOptions } from "../cli/lib/runs-command.mjs";
import { succeededNativeReceipt } from "./fixtures/agent-spawn-receipts.mjs";

const capable = (capabilities, transport = { kind: "local" }) => ({
  profile: { id: "local", transport, expected: { capabilities } },
});

/** A Dure terminal pane a person types in. */
const PANE = { HMUX_SESSION_ID: "session-pane", HMUX_WORKSPACE_ID: "workspace-pane" };

/** A Run record as agent_spawn.list lists it, started under `handle`. */
function runEntry(handle, agentId) {
  const receipt = succeededNativeReceipt();
  const { plan } = receipt;
  return { operationId: `${receipt.operationId}-${agentId}`, agentId, name: handle,
    providerId: plan.request.providerId, workspaceId: plan.workspaceId, projectId: plan.authority.projectId,
    launchState: receipt.state, createdAtMs: receipt.createdAtMs, updatedAtMs: receipt.updatedAtMs };
}

/** A backend that lists `runs`, each with its Agent's name once somebody gave
 * one (`givenName`), as agent_name.v1 keeps it. `refuse` answers every rename
 * with that code. */
function namesBackend(runs, { refuse } = {}) {
  const given = new Map();
  const requestBackend = vi.fn(async (_profile, request) => {
    const { body } = request;
    switch (request.operation) {
      case "agent_spawn.list":
        return { result: { schemaVersion: 1, nextCursor: null, runs: runs.filter((entry) => !body.selector ||
          [entry.name, entry.agentId, entry.operationId].includes(body.selector))
          .map((entry) => given.has(entry.agentId) ? { ...entry, givenName: given.get(entry.agentId) } : entry) } };
      case "agent_name.set": {
        if (refuse) {
          throw new BackendTransportError("backend_transport_remote_error",
            { details: { code: refuse, disposition: "terminal" } });
        }
        const name = body.name.trim();
        const changed = given.get(body.agentId) !== name;
        given.set(body.agentId, name);
        return { result: { schemaVersion: 1, name, changed } };
      }
      case "agent_runtime.projection.inspect":
        return { result: { schemaVersion: 1, state: "unmanaged", agentId: body.agentId } };
      default:
        throw new Error(`Unexpected operation ${request.operation}`);
    }
  });
  return { requestBackend };
}

function fixture({ capabilities = ["agent_name.v1"], transport, refuse, environment = {}, runs, callerBackend = async () => null,
  registry = { state: "absent", agents: [] } } = {}) {
  const backend = namesBackend(runs ?? [runEntry("codex-1", "agent-one"), runEntry("codex-2", "agent-two")],
    { refuse });
  const run = (args) => collectRunsCommand({ opts: parseRunsOptions(args), environment,
    resolveBackend: async () => capable(capabilities, transport), requestBackend: backend.requestBackend,
    loadRegistry: () => registry, callerBackend });
  const sent = () => backend.requestBackend.mock.calls.map(([, request]) => request)
    .filter((request) => request.operation === "agent_name.set");
  return { ...backend, run, sent };
}

describe("dure runs rename", () => {
  it("gives the Agent a name in plain words that list and show then print", async () => {
    const f = fixture();
    const renamed = await f.run(["rename", "codex-1", "  서버 메시지 "]);
    expect(renamed).toMatchObject({ ok: true, action: "rename", changed: true, called: "codex-1",
      name: "서버 메시지", run: { agentId: "agent-one", name: "codex-1", givenName: "서버 메시지" } });
    expect(f.sent()).toEqual([expect.objectContaining({ requiredCapabilities: ["agent_name.v1"],
      body: { schemaVersion: 1, agentId: "agent-one", name: "  서버 메시지 " } })]);
    expect(formatRunsCommand(renamed)).toBe("서버 메시지: renamed (it was codex-1). " +
      "Its worktree, branch and ID stay as they were.\nID: agent-one");

    const listed = await f.run(["list"]);
    expect(formatRunsCommand(listed).split("\n").slice(1).map((row) => row.split("\t")[0]))
      .toEqual(["서버 메시지 (codex-1)", "codex-2"]);
    // Its handle still selects it.
    const shown = await f.run(["show", "codex-1"]);
    expect(shown).toMatchObject({ ok: true, run: { agentId: "agent-one", givenName: "서버 메시지" } });
    expect(formatRunsCommand(shown).split("\n")[0])
      .toBe("서버 메시지: no runtime recorded on its backend, which open, switch-account and resume need");

    const again = await f.run(["rename", "agent-one", "서버 메시지"]);
    expect(formatRunsCommand(again)).toBe("서버 메시지: already its name.\nID: agent-one");
  });

  it("lists the handle, not the name again, beside a name the app shows too", async () => {
    const f = fixture({ registry: { state: "available",
      agents: [{ id: "agent-one", name: "codex-1", displayName: "Phone messages", provider: "codex" }] } });
    await f.run(["rename", "agent-one", "Phone messages"]);
    const [row] = formatRunsCommand(await f.run(["list"])).split("\n").slice(1);
    expect(row.split("\t")[0]).toBe("Phone messages (codex-1)");
  });

  it("lets this computer's backend look up who asks, a plain terminal pane too", async () => {
    for (const [environment, caller] of [
      [{ DURE_AGENT_ID: "agent-one" }, { agentId: "agent-one" }],
      [PANE, { session: { sessionId: "session-pane", workspaceId: "workspace-pane" } }],
    ]) {
      const f = fixture({ environment });
      expect(await f.run(["rename", "codex-1", "Phone messages"])).toMatchObject({ ok: true });
      expect(f.sent()[0].body).toEqual({ schemaVersion: 1, agentId: "agent-one", name: "Phone messages", caller });
    }
  });

  it("tells a server, which can't look up who asks, when an agent of this computer does", async () => {
    const registry = { state: "available",
      agents: [{ id: "agent-lead", name: "lead", provider: "codex", sessionId: "session-lead" }] };
    const asks = async (environment) => {
      const server = fixture({ environment, registry, transport: { kind: "ssh" } });
      expect(await server.run(["rename", "codex-1", "Phone messages"])).toMatchObject({ ok: true });
      return server.sent()[0].body;
    };
    const named = { schemaVersion: 1, agentId: "agent-one", name: "Phone messages" };
    // A Chat agent's tool shell, and a terminal agent's Session.
    for (const environment of [{ DURE_AGENT_ID: "agent-lead" },
      { HMUX_SESSION_ID: "session-lead", HMUX_WORKSPACE_ID: "workspace-lead" }]) {
      expect(await asks(environment)).toEqual({ ...named, by: "agent" });
    }
    // A person: in a terminal of their own, or in a pane no agent runs in.
    for (const environment of [{}, PANE]) expect(await asks(environment)).toEqual(named);
  });

  it("never waits on a Chat ID or an already listed Session to protect a person's name on a server", async () => {
    const callerBackend = vi.fn(async () => capable(["client_link.v1"]));
    const registry = { state: "available", agents: [{ id: "agent-lead", name: "lead", sessionId: PANE.HMUX_SESSION_ID }] };
    for (const environment of [{ DURE_AGENT_ID: "agent-lead" }, PANE]) {
      const server = fixture({ environment, registry, transport: { kind: "ssh" }, callerBackend });
      expect(await server.run(["rename", "codex-1", "Phone messages"])).toMatchObject({ ok: true });
      expect(server.sent()[0].body.by).toBe("agent");
      expect(callerBackend).not.toHaveBeenCalled();
    }
  });

  it("says why the backend refused a rename", async () => {
    const code = "agent_name_named_by_person";
    const message = "A person named this agent codex-1, and only a person renames it. " +
      "Nothing was changed. Ask the person to rename it in the app or from their own terminal.";
    const f = fixture({ refuse: code, environment: { DURE_AGENT_ID: "agent-lead" } });
    const refused = await f.run(["rename", "codex-1", "Phone messages"]);
    expect(refused).toMatchObject({ ok: false, error: { code, message } });
    expect(formatRunsCommand(refused)).toBe(`${code}: ${message}\nID: agent-one`);
  });

  it("asks nothing of a backend that keeps no names", async () => {
    const older = fixture({ capabilities: [] });
    const refused = await older.run(["rename", "codex-1", "Phone messages"]);
    expect(refused.error).toMatchObject({ code: "backend_capability_unsupported",
      details: { capability: "agent_name.v1" } });
    expect(older.sent()).toEqual([]);
  });

  it("refuses a Run page whose given name is no text", async () => {
    const f = fixture({ runs: [{ ...runEntry("codex-1", "agent-one"), givenName: 7 }] });
    expect((await f.run(["list"])).error.code).toBe("runs_response_invalid");
  });

  it("takes exactly one name with words in it", async () => {
    const f = fixture();
    for (const args of [["rename", "codex-1"], ["rename", "codex-1", "One", "Two"], ["rename", "codex-1", " "]]) {
      expect((await f.run(args)).error.code).toBe("runs_request_invalid");
    }
    expect(f.sent()).toEqual([]);
  });
});
