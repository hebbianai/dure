import { describe, expect, it, vi } from "vitest";
import { AGENT_NAME_CAPABILITY, agentNameInput } from "../cli/lib/agent-name.mjs";
import { BackendTransportError } from "../cli/lib/backend-transport.mjs";
import { collectRunsCommand, formatRunsCommand, parseRunsOptions } from "../cli/lib/runs-command.mjs";
import { succeededNativeReceipt } from "./fixtures/agent-spawn-receipts.mjs";

const capable = (capabilities) => ({
  profile: { id: "local", transport: { kind: "local" }, expected: { capabilities } },
});

/** A Run record as agent_spawn.list lists it, started under `handle`. */
function runEntry(handle, agentId) {
  const receipt = succeededNativeReceipt();
  const { plan } = receipt;
  return { operationId: `${receipt.operationId}-${agentId}`, agentId, name: handle,
    providerId: plan.request.providerId, workspaceId: plan.workspaceId, projectId: plan.authority.projectId,
    launchState: receipt.state, createdAtMs: receipt.createdAtMs, updatedAtMs: receipt.updatedAtMs };
}

/** A backend that lists `runs` and keeps their Agents' names as
 * agent_name.v1 does. `refuse` answers every rename with that code. */
function namesBackend(runs, { refuse } = {}) {
  const names = new Map(runs.map((entry) => [entry.agentId, { agentId: entry.agentId, name: entry.name }]));
  const requestBackend = vi.fn(async (_profile, request) => {
    const { body } = request;
    switch (request.operation) {
      case "agent_spawn.list":
        return { result: { schemaVersion: 1, nextCursor: null, runs: runs.filter((entry) => !body.selector ||
          [entry.name, entry.agentId, entry.operationId].includes(body.selector)) } };
      case "agent_name.list":
        return { result: { schemaVersion: 1, names: body.agentIds
          ? body.agentIds.map((agentId) => names.get(agentId)).filter(Boolean)
          : [...names.values()].filter((entry) => entry.namedBy && entry.name === body.name) } };
      case "agent_name.set": {
        if (refuse) {
          throw new BackendTransportError("backend_transport_remote_error",
            { details: { code: refuse, disposition: "terminal" } });
        }
        const held = names.get(body.agentId);
        const name = { agentId: body.agentId, name: body.name, namedBy: body.caller ? "agent" : "person" };
        const changed = held.name !== name.name || held.namedBy !== name.namedBy;
        names.set(body.agentId, name);
        return { result: { schemaVersion: 1, name, changed } };
      }
      case "agent_runtime.projection.inspect":
        return { result: { schemaVersion: 1, state: "unmanaged", agentId: body.agentId } };
      default:
        throw new Error(`Unexpected operation ${request.operation}`);
    }
  });
  return { names, requestBackend };
}

function fixture({ capabilities = [AGENT_NAME_CAPABILITY], refuse, environment = {} } = {}) {
  const runs = [runEntry("codex-1", "agent-one"), runEntry("codex-2", "agent-two")];
  const backend = namesBackend(runs, { refuse });
  const run = (args) => collectRunsCommand({ opts: parseRunsOptions(args), environment,
    resolveBackend: async () => capable(capabilities), requestBackend: backend.requestBackend });
  const sent = () => backend.requestBackend.mock.calls.map(([, request]) => request)
    .filter((request) => request.operation === "agent_name.set");
  return { ...backend, run, sent };
}

describe("dure runs rename", () => {
  it("gives the Agent a name in plain words that list and show then use", async () => {
    const f = fixture();
    const renamed = await f.run(["rename", "codex-1", "  서버 메시지 "]);
    expect(renamed).toMatchObject({ ok: true, action: "rename", changed: true, called: "codex-1",
      name: { agentId: "agent-one", name: "서버 메시지", namedBy: "person" },
      run: { agentId: "agent-one", name: "codex-1", displayName: "서버 메시지" } });
    expect(f.sent()).toEqual([expect.objectContaining({ requiredCapabilities: [AGENT_NAME_CAPABILITY],
      body: { schemaVersion: 1, agentId: "agent-one", name: "서버 메시지" } })]);
    expect(formatRunsCommand(renamed)).toBe("서버 메시지: renamed (it was codex-1). " +
      "Its worktree, branch and ID stay as they were.\nID: agent-one");

    const listed = await f.run(["list"]);
    expect(listed.runs.map(({ name, displayName }) => [name, displayName]))
      .toEqual([["codex-1", "서버 메시지"], ["codex-2", undefined]]);
    expect(formatRunsCommand(listed).split("\n").slice(1).map((row) => row.split("\t")[0]))
      .toEqual(["서버 메시지", "codex-2"]);

    const again = await f.run(["rename", "agent-one", "서버 메시지"]);
    expect(formatRunsCommand(again)).toBe("서버 메시지: already its name.\nID: agent-one");
  });

  it("finds the Agent by the name somebody gave it, after every other kind of selector", async () => {
    const f = fixture();
    await f.run(["rename", "codex-1", "Phone messages"]);
    const shown = await f.run(["show", "Phone messages"]);
    expect(shown).toMatchObject({ ok: true, run: { agentId: "agent-one", displayName: "Phone messages" } });
    expect(formatRunsCommand(shown).split("\n")[0])
      .toBe("Phone messages: no runtime recorded on its backend, which open, switch-account and resume need");
    // Its handle still selects it.
    expect(await f.run(["show", "codex-1"])).toMatchObject({ ok: true, run: { agentId: "agent-one" } });

    await f.run(["rename", "codex-2", "Phone messages"]);
    const both = await f.run(["show", "Phone messages"]);
    expect(both).toMatchObject({ ok: false, error: { code: "run_selector_ambiguous" } });
    expect(both.error.candidates.map(({ agentId, retry }) => [agentId, retry]))
      .toEqual([["agent-one", ["runs", "show", "agent-one", "--backend", "local"]],
        ["agent-two", ["runs", "show", "agent-two", "--backend", "local"]]]);
  });

  it("renames as the agent inside an agent's own shell", async () => {
    const f = fixture({ environment: { DURE_AGENT_ID: "agent-one" } });
    const renamed = await f.run(["rename", "codex-1", "Phone messages"]);
    expect(renamed.name.namedBy).toBe("agent");
    expect(f.sent()[0].body).toEqual({ schemaVersion: 1, agentId: "agent-one", name: "Phone messages",
      caller: { agentId: "agent-one" } });
  });

  it.each([
    ["agent_name_named_by_person", "A person named this agent codex-1, and only a person renames it. " +
      "Nothing was changed."],
    ["agent_name_not_under_caller", "An agent renames only itself and the agents under it, and codex-1 is " +
      "neither. Nothing was changed. Ask the person to rename it in the app or from their own terminal."],
  ])("says why the backend refused a rename (%s)", async (code, message) => {
    const f = fixture({ refuse: code, environment: { DURE_AGENT_ID: "agent-lead" } });
    const refused = await f.run(["rename", "codex-1", "Phone messages"]);
    expect(refused).toMatchObject({ ok: false, error: { code, message } });
    expect(formatRunsCommand(refused)).toBe(`${code}: ${message}\nID: agent-one`);
  });

  it("asks nothing for a name no Agent could have, or of a backend that keeps no names", async () => {
    for (const name of ["", "   ", "two\nlines", "가".repeat(61)]) {
      const f = fixture();
      const refused = await f.run(["rename", "codex-1", name]);
      expect(refused.error).toEqual({ code: "agent_name_invalid",
        message: "A name is one line of 1 to 60 characters. Nothing was changed." });
      expect(f.sent()).toEqual([]);
    }
    const older = fixture({ capabilities: [] });
    const refused = await older.run(["rename", "codex-1", "Phone messages"]);
    expect(refused.error).toMatchObject({ code: "backend_capability_unsupported",
      details: { capability: AGENT_NAME_CAPABILITY } });
    // An older backend lists its Runs by handle, asking nothing about names.
    const listed = await older.run(["list"]);
    expect(listed.runs.map(({ displayName }) => displayName)).toEqual([undefined, undefined]);
    expect(older.requestBackend.mock.calls.map(([, request]) => request.operation))
      .not.toContain("agent_name.list");
  });

  it("takes exactly one name", async () => {
    const f = fixture();
    for (const args of [["rename", "codex-1"], ["rename", "codex-1", "One", "Two"]]) {
      expect((await f.run(args)).error.code).toBe("runs_request_invalid");
    }
  });
});

describe("agentNameInput", () => {
  it("keeps one trimmed line of at most 60 characters", () => {
    expect(agentNameInput("  Phone messages ")).toBe("Phone messages");
    expect(agentNameInput("가".repeat(60))).toBe("가".repeat(60));
    for (const refused of [undefined, "", " ", "tab\there", "가".repeat(61)]) {
      expect(agentNameInput(refused)).toBeNull();
    }
  });
});
