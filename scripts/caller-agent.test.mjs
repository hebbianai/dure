import { describe, expect, it, vi } from "vitest";
import { BackendTransportError } from "../cli/lib/backend-transport.mjs";
import { callerAgent, callerForRun, isCallerAgent } from "../cli/lib/caller-agent.mjs";
import { refusal, runOf, sendBackend } from "./fixtures/send-backend.mjs";

// Which Agent a process runs for, and its name (#2023): the app's list first,
// else the Run record on this computer's backend.

const listed = { id: "agent-1", name: "codex-1", displayName: "Release QA", project: "Dure", sessionId: "session-1" };
const CHAT_RUN = { DURE_AGENT_ID: "agent-chat", HMUX_SESSION_ID: "claude-chat-relay", HMUX_WORKSPACE_ID: "workspace-chat" };
const TERMINAL_RUN = { HMUX_SESSION_ID: "session-term", HMUX_WORKSPACE_ID: "workspace-term" };

async function identify(environment, { agents = [listed], backend = {}, recorded = true } = {}) {
  const f = sendBackend({
    runs: [runOf({ agentId: "agent-chat", name: "chatty" }), runOf({ agentId: "agent-term", name: "worker" })],
    owners: { "session-term": ["agent-term"] }, ...backend,
  });
  const loadRegistry = vi.fn(() => agents && { agents });
  const caller = await callerAgent({ loadRegistry, environment, requestBackend: f.requestBackend,
    callerBackend: async () => (recorded ? f.backend : null) });
  return { caller, loadRegistry, operations: f.operations() };
}

describe("the Agent a process runs for", () => {
  it("keeps a listed terminal headless before adoption without certifying its origin", async () => {
    const f = sendBackend({ capabilities: ["client_link.v1"], answers: {
      "client_link.client": refusal("client_link_agent_unknown"),
    } });
    const scope = { loadRegistry: () => ({ agents: [{ ...listed, sessionId: "session-term" }] }),
      environment: TERMINAL_RUN, requestBackend: f.requestBackend, callerBackend: async () => f.backend };
    expect(await callerForRun(scope)).toEqual({ agentCaller: true, confirmed: false });
    expect(await isCallerAgent(scope)).toBe(true);
    expect(await isCallerAgent({ ...scope, forStart: true })).toBe(false);
  });

  it("recognizes a confirmed Session agent even when it has no Run or listed name", async () => {
    const f = sendBackend({ capabilities: ["client_link.v1"], answers: {
      "client_link.client": { clientId: "computer-0123456789", agentId: "agent-term" },
    } });
    const scope = { loadRegistry: () => ({ agents: [] }), environment: TERMINAL_RUN,
      requestBackend: f.requestBackend, callerBackend: async () => f.backend };
    expect(await isCallerAgent(scope)).toBe(true);
    expect(f.operations()).toEqual(["client_link.client"]);
  });

  it("prefers the backend's moved caller over a stale app session", async () => {
    const { caller } = await identify(TERMINAL_RUN, { agents: [{ ...listed, sessionId: "session-term" }],
      backend: { capabilities: ["client_link.v1"],
        answers: { "client_link.client": { clientId: "computer-0123456789", agentId: "agent-term" } } } });
    expect(caller.agents).toMatchObject([{ id: "agent-term", name: "worker" }]);
  });

  it("rejects an inherited Chat ID even if the app still lists it", async () => {
    const f = sendBackend({ capabilities: ["client_link.v1"], answers: {
      "client_link.client": refusal("client_link_agent_unknown"),
    } });
    const scope = { loadRegistry: () => ({ agents: [{ ...listed, id: CHAT_RUN.DURE_AGENT_ID }] }),
      environment: CHAT_RUN, requestBackend: f.requestBackend, callerBackend: async () => f.backend };
    expect(await callerAgent(scope)).toEqual({ source: "caller_agent", agents: [] });
    expect(await isCallerAgent(scope)).toBe(false);
  });

  it("names a moved terminal caller by the same local lookup as a Run", async () => {
    const { caller } = await identify(TERMINAL_RUN, { backend: {
      capabilities: ["client_link.v1"], owners: {},
      answers: { "client_link.client": { schemaVersion: 1, clientId: "computer-0123456789", agentId: "agent-term" } },
    } });
    expect(caller.agents).toMatchObject([{ id: "agent-term", name: "worker" }]);
  });

  it.each([
    ["the Agent ID a Chat agent's tool shell names", { ...CHAT_RUN, DURE_AGENT_ID: "agent-1" }, "caller_agent"],
    ["the Session it runs in", { HMUX_SESSION_ID: "session-1", HMUX_WORKSPACE_ID: "workspace-1" }, "session"],
  ])("is the one the app's list has by %s, without asking the backend", async (_case, environment, source) => {
    const { caller, operations } = await identify(environment);
    expect(caller).toEqual({ source, agents: [listed] });
    expect(operations).toEqual([]);
  });

  it.each([["lists other Agents", [listed]], ["lists none", []], ["has no list", undefined]])(
    "is named by its Run record when the app %s", async (_case, agents) => {
      expect((await identify(CHAT_RUN, { agents })).caller).toEqual({ source: "caller_agent",
        agents: [{ id: "agent-chat", name: "chatty", provider: "claude", sessionId: undefined }] });
      expect((await identify(TERMINAL_RUN, { agents })).caller).toEqual({ source: "session",
        agents: [{ id: "agent-term", name: "worker", provider: "claude", sessionId: "session-term" }] });
    });

  it("stays every Agent the app lists in one Session, which the backend does not settle", async () => {
    const agents = [{ ...listed, sessionId: "session-term" }, { ...listed, id: "agent-2", sessionId: "session-term" }];
    const { caller, operations } = await identify(TERMINAL_RUN, { agents });
    expect(caller).toEqual({ source: "session", agents });
    expect(operations).toEqual([]);
  });

  it("is never the Agent of the Session when the environment names another one that nothing knows", async () => {
    const { caller } = await identify({ ...CHAT_RUN, DURE_AGENT_ID: "agent-elsewhere", HMUX_SESSION_ID: "session-1" });
    expect(caller).toEqual({ source: "caller_agent", agents: [] });
  });

  it("is none in a Session the backend binds to several Agents", async () => {
    const { caller } = await identify(TERMINAL_RUN, { backend: { owners: { "session-term": ["agent-term", "agent-chat"] } } });
    expect(caller).toEqual({ source: "session", agents: [] });
  });

  it.each([
    ["does not answer", { backend: { answers: { "agent_spawn.list": new BackendTransportError("backend_transport_timeout") } } },
      "backend_transport_timeout"],
    ["answers no Run list", { backend: { answers: { "agent_spawn.list": { schemaVersion: 1 } } } }, "runs_response_invalid"],
  ])("says why it is not known when the backend %s", async (_case, options, unread) => {
    expect((await identify(CHAT_RUN, options)).caller).toEqual({ source: "caller_agent", agents: [], unread });
  });

  it("is none on a computer that records no backend", async () => {
    expect((await identify(CHAT_RUN, { recorded: false })).caller).toEqual({ source: "caller_agent", agents: [] });
  });

  it("does not hide a defect as an Agent the backend cannot name", async () => {
    await expect(identify(CHAT_RUN, { backend: { answers: { "agent_spawn.list": new TypeError("defect") } } }))
      .rejects.toThrow("defect");
  });

  it("is none outside an Agent, where neither the list nor the backend is read", async () => {
    const { caller, loadRegistry, operations } = await identify({});
    expect(caller).toEqual({ source: null, agents: [] });
    expect(loadRegistry).not.toHaveBeenCalled();
    expect(operations).toEqual([]);
  });
});
