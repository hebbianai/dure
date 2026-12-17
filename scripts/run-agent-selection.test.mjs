import { describe, expect, it, vi } from "vitest";
import { ambiguousSelectionText, listedAgentsAmbiguity } from "../cli/lib/run-agent-selection.mjs";
import { sendBackend } from "./fixtures/send-backend.mjs";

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
});
