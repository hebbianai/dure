import { describe, expect, it, vi } from "vitest";
import {
  ambiguousSelectionText, listRunRecords, listedAgentsAmbiguity, resolveRunAgent, selectRunRecord,
} from "../cli/lib/run-agent-selection.mjs";
import { formatRunCandidates } from "../cli/lib/run-candidates.mjs";
import { matchingAgents } from "../cli/lib/client-registry.mjs";
import { runOf, sendBackend } from "./fixtures/send-backend.mjs";

const listed = (id, project, extra = {}) => ({ id, name: "worker", project, sessionId: `session-${id}`, ...extra });
const terminal = (name) => ({ interactionProfile: "native_cli", sessionId: `session-${name}`, workspaceId: `workspace-${name}` });
const retry = (agentId) => ["send", agentId];

// The app's Agent list names Agents, and never says which of them still runs
// (#2454): two can share a project and a name, so project/name selects none.
describe("a selector several Agents of the app's Agent list share", () => {
  it("names each by its Agent ID when no name tells them apart, with how it runs now", async () => {
    const f = sendBackend({ agents: { "agent-live": terminal("live"), "agent-old": { state: "closed" } } });
    const agents = [listed("agent-live", "fixture"), listed("agent-old", "fixture")];
    const ambiguity = await listedAgentsAmbiguity({ selector: "worker", registry: { agents }, agents, retry,
      backendOf: async () => f.backend, requestBackend: f.requestBackend });
    expect(ambiguity.code).toBe("run_selector_ambiguous");
    expect(ambiguousSelectionText(ambiguity, "Nothing was sent.").split("\n")).toEqual([
      "2 Agents match worker. Retry with one of them:",
      "  worker\tfixture\tstable", "    dure send agent-live",
      "  worker\tfixture\tclosed:stopped", "    dure send agent-old",
      "Nothing was sent.",
    ]);
  });

  it("names one by project/name where that selects it alone", async () => {
    const f = sendBackend({ agents: { "agent-a": terminal("a"), "agent-b": terminal("b"), "agent-c": terminal("c") } });
    const agents = [listed("agent-a", "alpha"), listed("agent-b", "beta"), listed("agent-c", "beta")];
    const ambiguity = await listedAgentsAmbiguity({ selector: "worker", registry: { agents }, agents, retry,
      backendOf: async () => f.backend, requestBackend: f.requestBackend });
    expect(ambiguity.candidates.map((candidate) => candidate.selector)).toEqual(["alpha/worker", undefined, undefined]);
    expect(ambiguousSelectionText(ambiguity, "No Agent was selected.")).toContain(
      "  worker\talpha\tstable\n    dure send alpha/worker\n  worker\tbeta\tstable\n    dure send agent-b\n");
  });

  it("reads each Agent on the backend the list places it on, and one it cannot reach as unavailable", async () => {
    const f = sendBackend({ agents: { "agent-local": terminal("local") } });
    const onServer = listed("agent-remote", "fixture", { runtimeBinding: { source: "ssh", hostId: "host-1", backendProfileId: "devbox" } });
    const agents = [listed("agent-local", "fixture"), onServer];
    const backendOf = vi.fn(async (agent) => (agent === onServer ? { error: new Error("no devbox profile") } : f.backend));
    const ambiguity = await listedAgentsAmbiguity({ selector: "worker", registry: { agents }, agents, retry,
      backendOf, requestBackend: f.requestBackend });
    expect(backendOf.mock.calls.map(([agent]) => agent)).toEqual(agents);
    expect(ambiguity.candidates.map(({ agentId, state }) => [agentId, state]))
      .toEqual([["agent-local", "stable"], ["agent-remote", "unavailable"]]);
    expect(f.requests.map((request) => request.body.agentId)).toEqual(["agent-local"]);
  });

  it("selects neither of two Agents an ID beginning fits, here and on another computer (#2924)", async () => {
    const here = `agent-970661a0${"1".repeat(24)}`;
    const there = `agent-970661ff${"2".repeat(24)}`;
    const f = sendBackend({ agents: { [here]: terminal("here") } });
    const onServer = { ...listed(there, "fixture"), name: "builder",
      runtimeBinding: { source: "ssh", hostId: "host-1", backendProfileId: "devbox" } };
    const registry = { agents: [{ ...listed(here, "fixture"), name: "builder" }, onServer] };
    const agents = matchingAgents(registry, "970661");
    expect(agents.map((agent) => agent.id)).toEqual([here, there]);
    const ambiguity = await listedAgentsAmbiguity({ selector: "970661", registry, agents, retry,
      backendOf: async (agent) => (agent === onServer ? { error: new Error("no devbox profile") } : f.backend),
      requestBackend: f.requestBackend });
    // send carries this message in --json too, which keeps whole IDs.
    expect(ambiguousSelectionText(ambiguity, "Nothing was sent.").split("\n")).toEqual([
      "2 Agents match 970661. Retry with one of them:",
      "  builder\tfixture\tstable\ton this computer", `    dure send ${here}`,
      "  builder\tfixture\tunavailable\ton devbox", `    dure send ${there}`,
      "Nothing was sent.",
    ]);
  });
});

// A Run's operation and Agent IDs share their random part, so the backend's
// records, listed in operation order, hold every Run a beginning fits on one
// page; the app's Agent list holds none of them here (#2924).
describe("the beginning of a Run's Agent or operation ID", () => {
  const part = (head) => head.padEnd(32, "0");
  const run = (head, name) => runOf({ agentId: `agent-${part(head)}`, operationId: `spawn-${part(head)}`, name });
  const resolve = (f, selector) => resolveRunAgent({ selector, retry, registry: { state: "available", agents: [] },
    backend: f.backend, requestBackend: f.requestBackend });

  it("selects the one Run it fits, typed with or without its kind", async () => {
    const f = sendBackend({ runs: [run("970661a0", "builder"), run("970662", "other"), run("12345678", "far")] });
    for (const selector of ["970661", "agent-970661a", "spawn-970661a0"]) {
      expect((await resolve(f, selector)).run?.agentId).toBe(`agent-${part("970661a0")}`);
    }
    expect(f.requests.filter((request) => request.body.after).map((request) => request.body.after))
      .toEqual(["spawn-970661", "spawn-970661a", "spawn-970661a0"]);
  });

  it("selects none of several Runs it fits, and names each whole, or in text by the beginning that selects only it", async () => {
    const f = sendBackend({ runs: [run("970661a0", "builder"), run("970661ff", "builder")] });
    const { error } = await resolve(f, "970661");
    expect(error.code).toBe("run_selector_ambiguous");
    // send and wait carry this message in --json too, which keeps whole IDs.
    expect(ambiguousSelectionText(error).split("\n")).toEqual([
      "2 Runs match 970661. Retry with one of them:",
      "  builder\tqa\tsucceeded", `    dure send agent-${part("970661a0")}`,
      "  builder\tqa\tsucceeded", `    dure send agent-${part("970661ff")}`,
      "No Agent was selected.",
    ]);
    expect(formatRunCandidates(error.candidates, { short: true })).toEqual([
      "  builder\tqa\tsucceeded", "    dure send 970661a0",
      "  builder\tqa\tsucceeded", "    dure send 970661ff",
    ]);
  });

  it("selects none when a whole page fits, since more may follow it", async () => {
    const runs = Array.from({ length: 65 }, (_, i) => run(`970661${i.toString(16).padStart(2, "0")}`, "builder"));
    const { error } = await resolve(sendBackend({ runs }), "970661");
    expect(error.message).toBe("More than 64 Runs match 970661. Retry with one of them:");
  });

  it("selects it in the workspace asked for, only for a caller that reads on from a cursor", async () => {
    const f = sendBackend({ runs: [run("970661a0", "builder"), run("12345678", "far")] });
    const scope = { backend: f.backend, requestBackend: f.requestBackend };
    const listAfter = (cursor) => listRunRecords({ ...scope, cursor });
    const select = async (selector, options) => {
      const { page } = await listRunRecords({ ...scope, selector });
      return selectRunRecord({ page, selector, retry, ...scope, ...options });
    };
    expect((await select("970661a0", { listAfter })).run.agentId).toBe(`agent-${part("970661a0")}`);
    expect((await select("970661a0", { listAfter, workspaceId: "workspace-chat" })).run.agentId)
      .toBe(`agent-${part("970661a0")}`);
    expect((await select("970661a0", { listAfter, workspaceId: "workspace-other" })).error.message)
      .toContain("is in workspace workspace-other");
    // dure remove asks the app by name first, which knows no beginnings.
    expect(await select("970661a0", {})).toEqual({ run: undefined });
  });

  it("reads no further page for a whole ID no Run has, nor for a name the app's list has", async () => {
    const f = sendBackend({ runs: [run("970661a0", "builder")] });
    expect((await resolve(f, `agent-${part("abcdef12")}`)).error.code).toBe("run_not_found");
    const agent = { id: `agent-${part("abcdef12")}`, name: "abcdef12", sessionId: `session-${part("abcdef12")}` };
    await resolveRunAgent({ selector: "abcdef12", retry, registry: { state: "available", agents: [agent] },
      backend: f.backend, requestBackend: f.requestBackend });
    expect(f.requests.filter((request) => request.body.after)).toEqual([]);
  });

  it("weighs the Agents of the app's list that a beginning fits with the Runs it fits", async () => {
    const f = sendBackend({ runs: [run("970661a0", "builder"), run("abcdef99", "twin")] });
    const agent = { id: `agent-${part("abcdef12")}`, name: "lister", sessionId: `session-${part("abcdef12")}` };
    const registry = { state: "available", agents: [agent] };
    const { error } = await resolveRunAgent({ selector: "abcdef", retry, registry,
      backend: f.backend, requestBackend: f.requestBackend });
    expect(error.message).toBe("2 Agents match abcdef. Retry with one of them:");
    expect(error.candidates.map((candidate) => candidate.agentId)).toEqual([`agent-${part("abcdef99")}`, agent.id]);
    // A Run whose name is the beginning wins over the Agent whose ID it begins.
    const named = runOf({ agentId: `agent-${part("12345678")}`, operationId: `spawn-${part("12345678")}`, name: "abcdef12" });
    const g = sendBackend({ runs: [named] });
    expect((await resolveRunAgent({ selector: "abcdef12", retry, registry, backend: g.backend,
      requestBackend: g.requestBackend })).run.agentId).toBe(named.agentId);
  });

  it("lets a Run named like a beginning win, and finds no Run for one nothing fits", async () => {
    const named = runOf({ agentId: `agent-${part("12345678")}`, operationId: `spawn-${part("12345678")}`,
      name: "970661a0" });
    const f = sendBackend({ runs: [run("970661a0", "builder"), named] });
    expect((await resolve(f, "970661a0")).run.agentId).toBe(named.agentId);
    expect((await resolve(f, "abcdef12")).error.code).toBe("run_not_found");
  });
});

// --workspace takes the beginning of a workspace ID as text shows it, and
// one that fits the workspaces of several Runs selects none of them (#2924).
describe("the beginning of a workspace ID", () => {
  const part = (head) => head.padEnd(32, "0");
  const inWorkspace = (head, workspace, name = "builder") => runOf({ agentId: `agent-${part(head)}`,
    operationId: `spawn-${part(head)}`, name, workspaceId: `workspace-${part(workspace)}` });
  const resolve = (f, selector, workspaceId) => resolveRunAgent({ selector, workspaceId, retry,
    registry: { state: "available", agents: [] }, backend: f.backend, requestBackend: f.requestBackend });

  it("selects a Run by name or ID beginning in the one workspace it fits", async () => {
    const f = sendBackend({ runs: [inWorkspace("aaaaaaaa", "5e5e5e01"), inWorkspace("bbbbbbbb", "7a7a7a01")] });
    for (const workspace of ["5e5e5e", "workspace-5e5e5e01", `workspace-${part("5e5e5e01")}`]) {
      expect((await resolve(f, "builder", workspace)).run?.agentId).toBe(`agent-${part("aaaaaaaa")}`);
    }
    expect((await resolve(f, "aaaaaa", "5e5e5e")).run?.agentId).toBe(`agent-${part("aaaaaaaa")}`);
    expect((await resolve(f, "aaaaaa", "7a7a7a")).error.message).toContain("is in workspace 7a7a7a");
    // Five characters are no beginning, nor is a workspace's name part.
    expect((await resolve(f, "builder", "5e5e5")).error.code).toBe("run_not_found");
  });

  it("selects none of the Runs of two workspaces it fits, and names each by 8 characters in text", async () => {
    const f = sendBackend({ runs: [inWorkspace("aaaaaaaa", "5e5e5e01"), inWorkspace("bbbbbbbb", "5e5e5e02")] });
    const { error } = await resolve(f, "builder", "5e5e5e");
    expect(error.code).toBe("run_selector_ambiguous");
    expect(error.message).toBe("2 Runs match builder in workspaces that begin with 5e5e5e. Retry with one of them:");
    // --json keeps whole IDs.
    expect(error.candidates.map((candidate) => candidate.retry))
      .toEqual([["send", `agent-${part("aaaaaaaa")}`], ["send", `agent-${part("bbbbbbbb")}`]]);
    expect(formatRunCandidates(error.candidates, { short: true })).toEqual([
      "  builder\tqa\tsucceeded", "    dure send aaaaaaaa",
      "  builder\tqa\tsucceeded", "    dure send bbbbbbbb",
    ]);
  });

  it("counts the Runs of a page that more may follow as more than it holds", async () => {
    const others = Array.from({ length: 63 }, (_, i) => inWorkspace((0x10 + i).toString(16), "7a7a7a01"));
    const f = sendBackend({ runs: [inWorkspace("0a0a0a0a", "5e5e5e01"), inWorkspace("0b0b0b0b", "5e5e5e02"), ...others] });
    expect((await resolve(f, "builder", "5e5e5e")).error.message)
      .toBe("More than 2 Runs match builder in workspaces that begin with 5e5e5e. Retry with one of them:");
  });

  it("selects none of two Runs an ID beginning fits in two workspaces the workspace beginning fits", async () => {
    const f = sendBackend({ runs: [inWorkspace("970661a0", "5e5e5e01"), inWorkspace("970661ff", "5e5e5e02")] });
    const { error } = await resolve(f, "970661", "5e5e5e");
    expect(error.message).toBe("2 Runs match 970661 in workspaces that begin with 5e5e5e. Retry with one of them:");
    expect(formatRunCandidates(error.candidates, { short: true, besides: ["970661"] })).toEqual([
      "  builder\tqa\tsucceeded", "    dure send 970661a0",
      "  builder\tqa\tsucceeded", "    dure send 970661ff",
    ]);
  });

  it("selects an Agent with no Run record in the workspace its beginning fits", async () => {
    const id = `agent-${part("cccccccc")}`;
    const f = sendBackend({ agents: { [id]: terminal(part("5e5e5e01")) } });
    expect((await resolve(f, id, "5e5e5e")).agent?.agentId).toBe(id);
    expect((await resolve(f, id, "7a7a7a")).error.message).toContain("is in workspace 7a7a7a");
  });
});
