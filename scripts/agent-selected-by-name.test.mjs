// An Agent is found by the name somebody gave it, its handle or its ID (#1978).
// A word that is one Agent's handle and another's name selects neither.
import { describe, expect, it, vi } from "vitest";
import { collectAgentRemoval, formatAgentRemovalReport } from "../cli/lib/agent-remove-command.mjs";
import { collectAgentStop } from "../cli/lib/agent-stop-command.mjs";
import { agentNameKey, matchingAgents } from "../cli/lib/client-registry.mjs";
import { ambiguousSelectionText, checkedChoice, listRunRecords, resolveRunAgent }
  from "../cli/lib/run-agent-selection.mjs";
import { collectRunsCommand, parseRunsOptions } from "../cli/lib/runs-command.mjs";
import { findUnlistedTarget } from "../cli/lib/send-unlisted-target.mjs";
import { listRunRecords as listRunRecordsV0333 } from "./fixtures/run-list-reader-v0.3.33.mjs";
import { refusal, runOf, runtimeOf, sendBackend } from "./fixtures/send-backend.mjs";

const terminal = (name) => ({ interactionProfile: "native_cli", sessionId: `session-${name}`, workspaceId: `workspace-${name}` });
const handled = runOf({ agentId: "agent-handle", name: "fix-login" });
const named = runOf({ agentId: "agent-named", name: "fix-login-2", givenName: "fix-login" });
const phone = runOf({ agentId: "agent-phone", name: "codex-7", givenName: "Phone messages" });
const here = { "agent-handle": terminal("handle"), "agent-named": terminal("named"), "agent-phone": terminal("phone") };
const none = { state: "absent", agents: [] };
const retry = (agentId) => ["runs", "show", agentId];

const clashing = (options = {}) => sendBackend({ runs: [handled, named, phone], agents: here, ...options });
const select = (f, selector, options = {}) => resolveRunAgent({ selector, registry: none, retry, backend: f.backend,
  requestBackend: f.requestBackend, ...options });
/** What the command asked the backend to change. */
const changes = (f) => f.operations().filter((operation) =>
  !/^(agent_spawn\.list|projects\.list|agent_runtime\.projection\.inspect|sessions\.show)$/.test(operation));

describe("an Agent's name as a selector", () => {
  it.each(["Phone messages", "phone MESSAGES", "  Phone   messages ", "codex-7", "agent-phone", "op-agent-phone", "qa-app/phone messages"])(
    "finds the Agent by %j", async (selector) => {
      const f = clashing({ projects: { qa: "qa-app" } });
      expect((await select(f, selector)).run).toMatchObject({ agentId: "agent-phone" });
    });

  it("matches a whole name only", async () => {
    const f = clashing();
    for (const selector of ["Phone", "Phone message", "phone-messages"]) {
      expect((await select(f, selector)).error.code).toBe("run_not_found");
    }
  });

  it("finds a name with a slash in it, which sets no project apart", async () => {
    const f = sendBackend({ runs: [{ ...phone, givenName: "Fix login/logout" }], agents: here });
    expect((await select(f, "fix login/logout")).run).toMatchObject({ agentId: "agent-phone" });
  });

  it("sends to it when the app's list does not have it", async () => {
    const f = clashing();
    const found = await findUnlistedTarget("Phone messages", {}, { backend: f.backend, requestBackend: f.requestBackend, environment: {} });
    expect(found.agent).toMatchObject({ id: "agent-phone" });
  });

  it("says that an older backend finds agents by handle or ID only", async () => {
    const f = sendBackend({ answers: { "agent_spawn.list": refusal("agent_spawn_list_request_invalid") } });
    expect((await select(f, "Phone messages")).error).toEqual({ code: "run_not_found",
      message: 'No agent is named "Phone messages" on this computer. That backend finds agents by handle or ID only: ' +
        "use one of those (dure runs list shows them)." });
    await expect(select(f, "codex-7")).rejects.toThrow();
  });
});

/** The commands whose effect can't be taken back, each on "fix-login". */
const acts = (registry, requestApp, appServer) => ({
  "stop --keep": (f) => collectAgentStop({ selector: "fix-login", keep: true, registry, requestApp, appServer,
    requestBackend: f.requestBackend, resolveBackend: async () => f.backend }),
  stop: (f) => collectAgentStop({ selector: "fix-login", registry, requestApp, appServer, requestBackend: f.requestBackend,
    resolveBackend: async () => f.backend }),
  remove: (f) => collectAgentRemoval({ selector: "fix-login", registry, requestApp, appServer, requestBackend: f.requestBackend,
    resolveBackend: async () => f.backend }),
  "switch-account": (f) => collectRunsCommand({ opts: parseRunsOptions(["switch-account", "fix-login", "--account", "work", "--confirm-restart"]),
    environment: {}, resolveBackend: async () => f.backend, requestBackend: f.requestBackend, loadRegistry: () => registry,
    callerBackend: async () => null }),
});

it("keeps a reused Run name ambiguous for history and commands that can change an Agent", async () => {
  const requestApp = vi.fn();
  const sameName = () => clashing({ runs: [handled, { ...named, name: handled.name }], answers: {
    "agent_runtime.projection.inspect": ({ body: { agentId } }) => agentId === handled.agentId
      ? { ...runtimeOf(agentId, { state: "closed" }), closedBy: "agent_removal" } : runtimeOf(agentId, here[agentId]),
  } });
  const { error } = await select(sameName(), "fix-login");
  expect(error.code).toBe("run_selector_ambiguous");
  expect(error.candidates.map(({ agentId }) => agentId)).toEqual([handled.agentId, named.agentId]);
  for (const [name, command] of Object.entries(acts(none, requestApp))) {
    const f = sameName();
    expect(await command(f), name).toMatchObject({ ok: false, error: { code: "run_selector_ambiguous" } });
    expect(changes(f)).toEqual([]);
  }
  expect(requestApp).not.toHaveBeenCalled();
});

describe("a word that is one Agent's handle and another's name", () => {
  it("selects neither, and lists each with its name, handle and the command that picks it", async () => {
    const { error } = await select(clashing(), "fix-login");
    expect(error.code).toBe("run_selector_ambiguous");
    expect(error.candidates.map(({ agentId, name, givenName }) => [agentId, name, givenName])).toEqual([
      ["agent-handle", "fix-login", undefined], ["agent-named", "fix-login-2", "fix-login"]]);
    expect(ambiguousSelectionText(error).split("\n")).toEqual([
      '2 Agents on this computer match "fix-login": fix-login is the handle of one and the name of another. Retry with one of them:',
      "  fix-login\tqa\tstable", "    dure runs show agent-handle",
      "  fix-login (handle fix-login-2)\tqa\tstable", "    dure runs show agent-named",
      "No Agent was selected."]);
  });

  it("gives an exact ID to its own Agent, even when another is named that", async () => {
    const f = sendBackend({ runs: [handled, { ...named, givenName: "agent-handle" }], agents: here });
    expect((await select(f, "agent-handle")).run.agentId).toBe("agent-handle");
    expect((await select(f, "op-agent-handle")).run.agentId).toBe("agent-handle");
    expect((await select(f, "fix-login-2")).run.agentId).toBe("agent-named");
  });

  it("stays refused where a send picks the caller's own project among Agents of one name", async () => {
    const f = clashing({ runs: [handled, { ...named, projectId: "other" }],
      agents: { ...here, "agent-named": { ...terminal("named"), projectId: "other" } } });
    const live = { environment: { HMUX_SESSION_ID: "session-handle" } };
    expect((await select(f, "fix-login", { live })).error.code).toBe("run_selector_ambiguous");
  });

  it("does not count a removed Agent, and counts a stopped one only where no running Agent is asked for", async () => {
    const closed = (rest) => clashing({ answers: { "agent_runtime.projection.inspect": ({ body: { agentId } }) =>
      agentId === "agent-handle" ? { ...runtimeOf(agentId, { state: "closed" }), ...rest } : runtimeOf(agentId, here[agentId]) } });
    expect((await select(closed({ closedBy: "agent_removal" }), "fix-login")).run.agentId).toBe("agent-named");
    const live = { environment: {} };
    for (const stopped of [{ closedBy: "agent_stop" }, {}]) {
      expect((await select(closed(stopped), "fix-login")).error.code).toBe("run_selector_ambiguous");
      expect((await select(closed(stopped), "fix-login", { live })).run.agentId).toBe("agent-named");
    }
    // One that can't be read may be the one meant.
    const unreadable = clashing({ answers: { "agent_runtime.projection.inspect": refusal("agent_runtime_unavailable") } });
    expect((await select(unreadable, "fix-login", { live })).error.code).toBe("run_selector_ambiguous");
  });

  it("tells them apart by project, and prints each by its ID", async () => {
    const options = { runs: [handled, { ...named, projectId: "other" }], projects: { qa: "qa-app", other: "other-app" },
      agents: { ...here, "agent-named": { ...terminal("named"), projectId: "other" } } };
    expect((await select(clashing(options), "other-app/fix-login")).run.agentId).toBe("agent-named");
    const { error } = await select(clashing(options), "fix-login");
    expect(ambiguousSelectionText(error)).toContain("  fix-login\tqa-app\tstable\n    dure runs show agent-handle\n");
    const f = clashing(options);
    expect(await checkedChoice({ selector: "qa/fix-login", agent: listed.agents[0], requestBackend: f.requestBackend,
      resolveBackend: async () => f.backend, retry })).toEqual({ agent: listed.agents[0] });
  });

  const listed = { state: "available", agents: [{ id: "agent-handle", name: "fix-login", project: "qa", provider: "claude",
    sessionId: "session-handle", runtimeBinding: { source: "local", hostId: "local" } }] };

  const both = { ...listed, agents: [listed.agents[0], { ...listed.agents[0], id: "agent-named", name: "fix-login-2",
    displayName: "fix-login", sessionId: "session-named" }] };
  const appServer = { port: 4321, token: "t" };

  // The app's list knows only the Agents it shows; its backend knows the rest.
  it.each([["neither", none], ["one", listed], ["both", both]])(
    "changes nothing for stop, remove and switch-account, with %s in the app's list", async (_case, registry) => {
      const requestApp = vi.fn(async () =>
        new Response(JSON.stringify({ ok: false, error: { code: "pane_not_found", message: "not shown" } })));
      for (const command of Object.values(acts(registry, requestApp, registry === none ? undefined : appServer))) {
        const f = clashing();
        const report = await command(f);
        expect(report.ok).toBe(false);
        expect(report.error.code).toBe("run_selector_ambiguous");
        expect(report.error.candidates.map(({ agentId }) => agentId).sort()).toEqual(["agent-handle", "agent-named"]);
        expect(changes(f)).toEqual([]);
      }
      expect(requestApp).not.toHaveBeenCalled();
    });

  it("changes nothing where the backend can't say whether another Agent is named that, and prints the ID", async () => {
    const requestApp = vi.fn();
    for (const [name, command] of Object.entries(acts(listed, requestApp, appServer))) {
      const f = clashing({ answers: { "agent_spawn.list": refusal("backend_busy") } });
      const report = await command(f);
      expect(report.ok, name).toBe(false);
      expect(report.error.code).toBe("agent_list_incomplete");
      expect(report.error.message).toContain("Couldn't check this computer for another Agent named \"fix-login\". " +
        `To be sure, use its ID: dure ${name === "switch-account" ? "runs switch-account" : name.split(" ")[0]} agent-handle`);
      expect(changes(f)).toEqual([]);
    }
    expect(requestApp).not.toHaveBeenCalled();
    // A send, or a look, goes by the list.
    const f = clashing({ answers: { "agent_spawn.list": refusal("backend_busy") } });
    expect(await checkedChoice({ selector: "fix-login", agent: listed.agents[0], requestBackend: f.requestBackend,
      resolveBackend: async () => f.backend, retry })).toEqual({ agent: listed.agents[0] });
  });

  it("gives another Agent's exact ID to that Agent, not to a listed one that is named it", async () => {
    const registry = { ...listed, agents: [{ ...listed.agents[0], displayName: "agent-named" }] };
    expect((await select(clashing(), "agent-named", { registry })).run.agentId).toBe("agent-named");
    const f = clashing();
    const requestApp = vi.fn();
    await collectAgentRemoval({ selector: "agent-named", registry, appServer, requestApp, requestBackend: f.requestBackend,
      resolveBackend: async () => f.backend });
    expect(requestApp).not.toHaveBeenCalled();
    expect(JSON.stringify(f.requests)).not.toContain("agent-handle");
  });

  it("prints a removal for each", async () => {
    const f = clashing();
    const report = await collectAgentRemoval({ selector: "fix-login", registry: listed, requestBackend: f.requestBackend,
      resolveBackend: async () => f.backend });
    expect(formatAgentRemovalReport(report, "fix-login")).toContain("dure remove agent-named --yes");
  });

  it("is found for send and send-keys to an Agent of the list, and not for its ID", async () => {
    const f = clashing();
    const choice = (selector) => checkedChoice({ selector, agent: listed.agents[0], requestBackend: f.requestBackend,
      resolveBackend: async () => f.backend, retry: (agentId) => ["send-keys", agentId] });
    expect((await choice("fix-login")).error.candidates.map((candidate) => candidate.retry)).toEqual([
      ["send-keys", "agent-handle"], ["send-keys", "agent-named"]]);
    expect(await choice("agent-handle")).toEqual({ agent: listed.agents[0] });
    expect((await choice("qa/fix-login")).error.candidates).toHaveLength(2);
  });

  it("selects neither in the app's own list, whatever the caller's project", () => {
    const agents = [listed.agents[0], { ...listed.agents[0], id: "agent-named", name: "fix-login-2", displayName: "Fix-Login",
      project: "other", sessionId: "session-named" }];
    expect(matchingAgents({ agents }, "fix-login", { callerSessionId: "session-handle" })).toHaveLength(2);
    expect(matchingAgents({ agents }, "other/FIX-LOGIN").map(({ id }) => id)).toEqual(["agent-named"]);
    expect(agentNameKey(" Fix \n LOGIN ")).toBe("fix login");
  });
});

// The backend can be newer than the CLI that asks it.
describe("the CLI of Dure 0.3.33 against the answer to a clash", () => {
  it("stops, and takes neither Agent", async () => {
    const f = clashing();
    const old = await listRunRecordsV0333({ backend: f.backend, requestBackend: f.requestBackend, selector: "fix-login" });
    expect(old).toEqual({ error: { code: "runs_response_invalid" } });
    expect((await listRunRecords({ backend: f.backend, requestBackend: f.requestBackend, selector: "fix-login" })).page.runs)
      .toHaveLength(2);
  });

  it("still finds an Agent by its handle", async () => {
    const f = clashing();
    const old = await listRunRecordsV0333({ backend: f.backend, requestBackend: f.requestBackend, selector: "codex-7" });
    expect(old.page.runs.map(({ agentId }) => agentId)).toEqual(["agent-phone"]);
  });
});
