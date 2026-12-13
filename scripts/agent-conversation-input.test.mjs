import { createServer as createHttpServer } from "node:http";
import { createServer } from "node:net";
import { afterEach, describe, expect, it, vi } from "vitest";
import { findChatAgent, sendAgentConversationInput } from "../cli/lib/agent-conversation-input.mjs";
import { AppControlClientError, isAppUnreached } from "../cli/lib/app-control-client.mjs";
import { BackendTransportError } from "../cli/lib/backend-transport.mjs";
import { sendStructuredAgentInput } from "../cli/lib/structured-agent-input.mjs";
import { chatAuthority, stableRuntimeObservation, terminalAuthority, unmanagedRuntimeObservation }
  from "./fixtures/agent-runtime-observations.mjs";

afterEach(() => vi.restoreAllMocks());

const INSPECT = "agent_runtime.projection.inspect";
const runtime = { runtimeGeneration: "runtime-1", providerEpoch: "epoch-1" };
const binding = (agentId = "agent-1") => ({ schemaVersion: 1, agentId, providerId: "claude",
  interactionSessionId: `interaction-${agentId}`, runtime });
const chat = (agentId = "agent-1") => stableRuntimeObservation({ agentId, authority: chatAuthority(binding(agentId)) });
const backend = { profile: { id: "local", expected: { capabilities: [] } }, transportOptions: { deadlineMs: 5 } };
const agent = { id: "agent-1", name: "work-6", interactionProfile: { schemaVersion: 1, kind: "structured_protocol",
  backendProfileId: "local", interactionSessionId: "interaction-agent-1" } };
const run = (name, agentId) => ({ agentId, operationId: `operation-${agentId}`, name, providerId: "claude",
  workspaceId: "workspace-1", projectId: "project-1", launchState: "succeeded", createdAtMs: 1, updatedAtMs: 2 });
const refused = (code) => new BackendTransportError("backend_transport_remote_error", { details: { code } });

/** A backend that answers each operation with `answers[operation]`: a
 * result, an error to throw, or a list of those taken in order. */
function fakeBackend(answers) {
  const requests = [];
  const requestBackend = vi.fn(async (profile, request, options) => {
    requests.push({ profile: profile.id, operation: request.operation, body: request.body, options });
    const listed = answers[request.operation];
    const answer = Array.isArray(listed) ? listed.shift() : listed;
    if (answer instanceof Error) throw answer;
    if (answer === undefined) throw new Error(`unexpected ${request.operation}`);
    return { result: answer };
  });
  return { requestBackend, requests, operations: () => requests.map((request) => request.operation) };
}

const conversation = (activeTurn = null) => ({
  [INSPECT]: chat(),
  "agent_conversation.read": { schemaVersion: 1, read: { type: "page", page: { binding: binding(), activeTurn } } },
});
const receipt = (state, extra = {}) => ({ schemaVersion: 1, receipt: { state, ...extra } });

function send(answers, extra = {}) {
  const fake = fakeBackend(answers);
  let id = 0;
  const result = sendAgentConversationInput({ agent, text: "hello", backend, requestBackend: fake.requestBackend,
    now: () => 1_000, newId: () => `id-${++id}`, ...extra });
  return { fake, result };
}

describe("sendAgentConversationInput", () => {
  it("starts a turn in an idle conversation", async () => {
    const { fake, result } = send({ ...conversation(), "agent_conversation.start_turn": receipt("accepted") });
    expect(await result).toEqual({ agentId: "agent-1", sessionId: "interaction-agent-1", enter: true, byteLength: 6,
      receipt: { kind: "structured_chat", delivery: "sent" } });
    expect(fake.operations()).toEqual([INSPECT, "agent_conversation.read", "agent_conversation.start_turn"]);
    expect(fake.requests[1].body).toEqual({ schemaVersion: 1, interactionSessionId: "interaction-agent-1",
      direction: "tail", cursor: null, limit: 1 });
    expect(fake.requests[2].body).toEqual({ schemaVersion: 1, interactionSessionId: "interaction-agent-1", runtime,
      turnId: "cli-turn-id-1", clientMessageId: "cli-message-id-2", input: "hello", requestedAtMs: 1_000 });
    expect(fake.requests[2].options).toMatchObject({ deadlineMs: 5, maxResponseBytes: 2 * 1024 * 1024 });
  });

  it("steers the running turn", async () => {
    const { fake, result } = send({ ...conversation({ turnId: "turn-7", clientMessageId: "message-7" }),
      "agent_conversation.steer_turn": receipt("accepted") });
    expect((await result).receipt.delivery).toBe("steered");
    expect(fake.requests.at(-1)).toMatchObject({ operation: "agent_conversation.steer_turn",
      body: { turnId: "turn-7", clientMessageId: "cli-message-id-1" } });
  });

  it("queues behind a turn its provider cannot steer, with new IDs", async () => {
    const stderr = vi.spyOn(process.stderr, "write").mockImplementation(() => true);
    const { fake, result } = send({ ...conversation({ turnId: "turn-7", clientMessageId: "message-7" }),
      "agent_conversation.steer_turn": refused("agent_conversation_steer_unsupported"),
      "agent_conversation.enqueue_turn": receipt("queued") });
    expect((await result).receipt.delivery).toBe("queued");
    const [steer, queue] = fake.requests.slice(-2);
    expect(queue.operation).toBe("agent_conversation.enqueue_turn");
    expect(queue.body.turnId).not.toBe("turn-7");
    expect(queue.body.clientMessageId).not.toBe(steer.body.clientMessageId);
    expect(stderr).not.toHaveBeenCalled();
  });

  it("queues for a provider that is not running and says so", async () => {
    const stderr = vi.spyOn(process.stderr, "write").mockImplementation(() => true);
    const { fake, result } = send({ ...conversation(),
      "agent_conversation.start_turn": refused("agent_conversation_runtime_unavailable"),
      "agent_conversation.enqueue_turn": receipt("dispatched") });
    expect((await result).receipt.delivery).toBe("queued");
    expect(fake.operations().slice(-2)).toEqual(["agent_conversation.start_turn", "agent_conversation.enqueue_turn"]);
    expect(stderr.mock.calls.join("")).toBe("work-6's provider is not running, so the message waits in its queue; " +
      "the backend starts the provider again to take it.\n");
  });

  it("states a refusal as nothing sent", async () => {
    const { fake, result } = send({ ...conversation(),
      "agent_conversation.start_turn": refused("agent_conversation_request_invalid") });
    await expect(result).rejects.toThrow("work-6's conversation refused the message " +
      "(agent_conversation_request_invalid). Nothing was sent.");
    expect(fake.operations().at(-1)).toBe("agent_conversation.start_turn");
  });

  it("never retries a write whose answer was lost", async () => {
    const { fake, result } = send({ ...conversation(),
      "agent_conversation.start_turn": new BackendTransportError("backend_transport_timeout") });
    await expect(result).rejects.toThrow("Delivery to work-6's conversation is uncertain (backend_transport_timeout) " +
      "and was not retried. Read it with dure transcript agent-1 before sending again.");
    expect(fake.operations().filter((operation) => operation.endsWith("_turn"))).toHaveLength(1);
  });

  it.each([
    [receipt("failed", { providerReceipt: { errorCode: "overloaded", errorDetail: "try later" } }),
      "work-6's provider did not take the message (overloaded: try later). Read the conversation with dure transcript agent-1."],
    [receipt("uncertain"), "Delivery to work-6's conversation is unconfirmed (uncertain) and was not retried."],
  ])("reports a receipt that did not accept the turn", async (answer, message) => {
    const { result } = send({ ...conversation(), "agent_conversation.start_turn": answer });
    await expect(result).rejects.toThrow(message);
  });

  it.each([
    ["moved to its terminal", stableRuntimeObservation({ agentId: "agent-1", authority: terminalAuthority })],
    ["stopped or unknown", unmanagedRuntimeObservation("agent-1")],
  ])("refuses an Agent %s without writing", async (_state, observation) => {
    const { fake, result } = send({ [INSPECT]: observation });
    await expect(result).rejects.toThrow("work-6 does not run as a chat Agent now: it is stopped, changing runtime " +
      "or moved to its terminal. Nothing was sent.");
    expect(fake.operations()).toEqual([INSPECT]);
  });

  it.each(["", " \n"])("refuses empty input, as `dure enter` sends, before asking the backend: %j", async (text) => {
    const { fake, result } = send({}, { text });
    await expect(result).rejects.toThrow("Chat input must not be empty. Nothing was sent.");
    expect(fake.requests).toEqual([]);
  });
});

describe("findChatAgent", () => {
  const lookup = (selector, answers, selected = backend) => {
    const fake = fakeBackend(answers);
    return { fake, result: findChatAgent({ selector, backend: selected, requestBackend: fake.requestBackend }) };
  };
  const runs = (...entries) => ({ schemaVersion: 1, nextCursor: null, runs: entries });

  it("selects a chat Run by name", async () => {
    const { fake, result } = lookup("work-6", { "agent_spawn.list": runs(run("work-6", "agent-1")), [INSPECT]: chat() });
    expect(await result).toEqual(agent);
    expect(fake.requests.map((request) => [request.operation, request.body])).toEqual([
      ["agent_spawn.list", { schemaVersion: 1, selector: "work-6" }],
      [INSPECT, { schemaVersion: 1, agentId: "agent-1" }]]);
  });

  it("selects an Agent ID that has no Run record, by its ID", async () => {
    const { result } = lookup("agent-1", { "agent_spawn.list": runs(), [INSPECT]: chat() });
    expect(await result).toMatchObject({ id: "agent-1", name: "agent-1" });
  });

  it("leaves an Agent that runs in its terminal, and an unknown selector, to the exact Session path", async () => {
    const terminal = lookup("work-7", { "agent_spawn.list": runs(run("work-7", "agent-7")),
      [INSPECT]: stableRuntimeObservation({ agentId: "agent-7", authority: terminalAuthority }) });
    expect(await terminal.result).toBeNull();
    const unknown = lookup("session-1", { "agent_spawn.list": runs(), [INSPECT]: unmanagedRuntimeObservation("session-1") });
    expect(await unknown.result).toBeNull();
  });

  it("asks nothing without a backend on this machine or for a selector no ID can be", async () => {
    const unconfigured = lookup("work-6", {}, { error: { code: "backend_profiles_config_missing" } });
    expect(await unconfigured.result).toBeNull();
    const qualified = lookup("project/work-6", {});
    expect(await qualified.result).toBeNull();
    expect([...unconfigured.fake.requests, ...qualified.fake.requests]).toEqual([]);
  });

  it("reads an Agent ID alone from a backend without Run records", async () => {
    const { fake, result } = lookup("agent-1", {
      "agent_spawn.list": new BackendTransportError("backend_transport_capability_missing"), [INSPECT]: chat() });
    expect(await result).toMatchObject({ id: "agent-1" });
    expect(fake.operations()).toEqual(["agent_spawn.list", INSPECT]);
  });

  it("selects the one chat Agent among Runs that share its name", async () => {
    const { result } = lookup("work-6", { "agent_spawn.list": runs(run("work-6", "agent-1"), run("work-6", "agent-7")),
      [INSPECT]: [chat(), stableRuntimeObservation({ agentId: "agent-7", authority: terminalAuthority })] });
    expect(await result).toEqual(agent);
  });

  it("refuses a name several chat Agents share and names the send for each", async () => {
    const { result } = lookup("work-6", { "agent_spawn.list": runs(run("work-6", "agent-1"), run("work-6", "agent-2")),
      [INSPECT]: [chat("agent-1"), chat("agent-2")] });
    await expect(result).rejects.toThrow("2 chat Agents match work-6. Retry with one of them:\n" +
      "  work-6\tproject-1\tsucceeded\n    dure send agent-1\n" +
      "  work-6\tproject-1\tsucceeded\n    dure send agent-2\nNothing was sent.");
  });

  it("refuses the send when the backend cannot answer", async () => {
    const { result } = lookup("work-6", { "agent_spawn.list": new BackendTransportError("backend_transport_timeout") });
    await expect(result).rejects.toThrow("Could not look up work-6 on backend local (backend_transport_timeout). " +
      "Nothing was sent.");
  });
});

describe("sendStructuredAgentInput routes", () => {
  const route = (extra, answers = { ...conversation(), "agent_conversation.start_turn": receipt("accepted") }) => {
    const fake = fakeBackend(answers);
    const resolveBackend = vi.fn(async () => backend);
    const result = sendStructuredAgentInput({ agent, text: "hello", enter: true, descriptor: null,
      registry: { agents: [agent] }, resolveBackend, requestBackend: fake.requestBackend, ...extra });
    return { fake, resolveBackend, result };
  };

  /** A descriptor whose port nothing listens on, as a quit app leaves it. */
  async function quitAppDescriptor() {
    const server = createServer();
    await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
    const { port } = server.address();
    await new Promise((resolve) => server.close(resolve));
    return { port, token: "stale-token" };
  }

  it.each([["no app", null], ["a quit app", "quit"]])("takes the backend when %s takes the input", async (_name, app) => {
    const descriptor = app ? await quitAppDescriptor() : null;
    const { fake, resolveBackend, result } = route({ descriptor });
    expect((await result).receipt).toEqual({ kind: "structured_chat", delivery: "sent" });
    expect(resolveBackend).toHaveBeenCalledWith("local");
    expect(fake.operations().at(-1)).toBe("agent_conversation.start_turn");
  });

  it("never takes the backend once an app may have acted", async () => {
    // The app reads the request and drops the connection without an answer.
    const server = createHttpServer((request) => request.on("end", () => request.socket.destroy()).resume());
    await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
    try {
      const { fake, result } = route({ descriptor: { port: server.address().port, token: "token" } });
      await expect(result).rejects.toThrow("Dure client request failed");
      expect(fake.requests).toEqual([]);
    } finally {
      await new Promise((resolve) => server.close(resolve));
    }
    for (const code of ["client_request_timeout", "client_response_failed", "client_response_invalid", "unauthorized"]) {
      expect(isAppUnreached(new AppControlClientError(code, "failed")), code).toBe(false);
    }
  });

  it("keeps what only the app has with the app", async () => {
    const listed = route({ enter: false });
    await expect(listed.result).rejects.toThrow("No connected Dure client was found.");
    const unlisted = route({ registry: { agents: [] }, windowLabel: "main", idempotencyKey: "key-1" });
    await expect(unlisted.result).rejects.toThrow("--window-label, --idempotency-key need the Dure app, whose Agent " +
      "list does not hold work-6. Nothing was sent.");
    expect([...listed.fake.requests, ...unlisted.fake.requests]).toEqual([]);
  });

  it("goes straight to the backend for an Agent the app does not list", async () => {
    const { fake, result } = route({ registry: { agents: [] }, descriptor: { port: 1, token: "unused" } });
    expect((await result).receipt.delivery).toBe("sent");
    expect(fake.operations()).toContain("agent_conversation.start_turn");
  });
});
