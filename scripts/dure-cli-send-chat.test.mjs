import { afterEach, describe, expect, it, vi } from "vitest";
import { BackendTransportError } from "../cli/lib/backend-transport.mjs";
import { ChatInputError, sendChatInput } from "../cli/lib/chat-input.mjs";
import { parseOpts } from "../cli/lib/cli-options.mjs";
import { runSendCommand } from "../cli/lib/send-command.mjs";
import { sendToUnlistedTarget } from "../cli/lib/send-unlisted-target.mjs";

afterEach(() => vi.restoreAllMocks());

const RESOLVE = "agent_runtime.native_session.resolve.v1";
const binding = {
  schemaVersion: 1, agentId: "agent-chat", interactionSessionId: "claude-chat-conversation",
  runtime: { runtimeGeneration: "claude-runtime-1", providerEpoch: "claude-query-1" },
};

/** `agent_runtime.projection.inspect` for `agentId`, shaped as a current
 * backend answers it: a stable runtime with `interactionProfile`, or none. */
function runtimeOf(agentId, interactionProfile) {
  if (!interactionProfile) return { schemaVersion: 1, state: "unmanaged", agentId };
  const workspace = { workspaceId: "workspace-chat", projectId: "qa", rootPath: "/repo" };
  return { schemaVersion: 1, state: "stable",
    receipt: { schemaVersion: 1, agentId, selectionRevision: 1, providerId: "claude",
      executionProfile: { kind: "provider_default" }, permissionMode: "skip_permissions",
      providerConversationRef: null, launchIdempotencyKey: null,
      authority: { interactionProfile, binding: { ...binding, agentId } } },
    projectionContext: { schemaVersion: 1, identity: { kind: "registered" },
      agent: { agentId, providerId: "claude", workspaceId: "workspace-chat" },
      workspace, project: { projectId: "qa", rootPath: "/repo" } } };
}

/** A provider without a mid-turn channel: the backend records the steer
 * as failed, then refuses it. */
const STEER_REFUSED = Symbol("steer refused");
const RUNNING = { "agent_conversation.read": { read: { type: "page", page: { activeTurn: { turnId: "turn-9" } } } } };

function refusal(code) {
  return new BackendTransportError("backend_transport_remote_error", { details: { code, disposition: "terminal" } });
}

/** A backend whose chat agent is `agent-chat`; `answers` overrides what an
 * operation returns (a value, or an Error to throw). Like the store, it keeps
 * every input it recorded by message ID: a started or steered message keeps
 * its turn effect even when the provider refused it, so that ID cannot be
 * queued again, and inspect_input reads what became of an ID. */
function chatBackend(answers = {}) {
  const requests = [];
  const inputs = new Map();
  const record = (kind, receipt) => {
    inputs.set(receipt.intent.clientMessageId, { kind, receipt });
    return { receipt };
  };
  const accepted = (request) => record("turn", { intent: request.body, state: "accepted" });
  const defaults = {
    "agent_runtime.projection.inspect": (request) =>
      runtimeOf(request.body.agentId, request.body.agentId === "agent-chat" ? "structured_protocol" : undefined),
    [RESOLVE]: (request) => ({ schemaVersion: 1, sessionId: request.body.sessionId, complete: true, agents: [],
      chatRuntime: request.body.sessionId === "claude-chat-relay"
        ? { state: "agent", agentId: "agent-chat" } : { state: "none" } }),
    "agent_conversation.inspect": () => ({ schemaVersion: 1, binding }),
    "agent_conversation.inspect_input": (request) =>
      ({ schemaVersion: 1, input: inputs.get(request.body.clientMessageId) ?? null }),
    "agent_conversation.read": () => ({ schemaVersion: 1, read: { type: "page", page: { activeTurn: null } } }),
    "agent_conversation.start_turn": accepted,
    "agent_conversation.steer_turn": accepted,
    "agent_conversation.enqueue_turn": (request) => inputs.get(request.body.clientMessageId)?.kind === "turn"
      ? refusal("agent_conversation_conflict")
      : record("queued", { intent: request.body, state: "queued" }),
  };
  return {
    requests,
    writes: () => requests.filter((request) => /_turn$/.test(request.operation)),
    backend: { profile: { id: "local", expected: { capabilities: [RESOLVE] } }, transportOptions: {} },
    requestBackend: vi.fn(async (_profile, request) => {
      requests.push(request);
      const answer = answers[request.operation] ?? defaults[request.operation];
      if (answer === STEER_REFUSED) {
        record("turn", { intent: request.body, state: "failed",
          providerReceipt: { errorCode: "steer_unsupported", errorDetail: "no mid-turn input" } });
        throw refusal("agent_conversation_steer_unsupported");
      }
      const result = typeof answer === "function" ? answer(request) : answer;
      if (result instanceof Error) throw result;
      return { result };
    }),
  };
}

const send = (f, overrides = {}) => sendChatInput({
  agentId: "agent-chat", text: "hello", idempotencyKey: "key-1", now: () => 7,
  backend: f.backend, requestBackend: f.requestBackend, ...overrides,
});

describe("chat input through the backend's conversation", () => {
  it("starts a turn when none runs, and only an accepted receipt counts as sent", async () => {
    const f = chatBackend();
    const input = await send(f);
    expect(input).toEqual({ agentId: "agent-chat", sessionId: "claude-chat-conversation", enter: true,
      byteLength: 6, receipt: { kind: "structured_chat", delivery: "sent" } });
    const [start] = f.writes();
    expect(start).toMatchObject({ operation: "agent_conversation.start_turn",
      requiredCapabilities: ["agent_conversation.start_turn"],
      body: { schemaVersion: 1, interactionSessionId: "claude-chat-conversation", runtime: binding.runtime,
        input: "hello", requestedAtMs: 7 } });
    expect(start.body.turnId).toMatch(/^dure-send-turn-[0-9a-f]{32}$/);
    expect(start.body.clientMessageId).toMatch(/^dure-send-[0-9a-f]{32}$/);
    expect(f.writes()).toHaveLength(1);
  });

  it("steers the running turn", async () => {
    const f = chatBackend({ "agent_conversation.read": { read: { type: "page", page: { activeTurn: { turnId: "turn-9" } } } } });
    expect((await send(f)).receipt.delivery).toBe("steered");
    expect(f.writes()).toMatchObject([{ operation: "agent_conversation.steer_turn", body: { turnId: "turn-9" } }]);
  });

  it.each([
    ["a provider that cannot steer", { ...RUNNING, "agent_conversation.steer_turn": STEER_REFUSED }],
    ["a provider that exited", { "agent_conversation.start_turn": refusal("agent_conversation_runtime_unavailable") }],
  ])("queues the message for %s, under IDs of its own", async (_case, answers) => {
    const f = chatBackend(answers);
    expect((await send(f)).receipt.delivery).toBe("queued");
    const [first, queued] = f.writes();
    expect(queued.operation).toBe("agent_conversation.enqueue_turn");
    expect(queued.body.clientMessageId).toMatch(/^dure-send-queued-[0-9a-f]{32}$/);
    expect(queued.body.turnId).toMatch(/^dure-send-queued-turn-[0-9a-f]{32}$/);
    expect(queued.body.clientMessageId).not.toBe(first.body.clientMessageId);
    expect(f.writes()).toHaveLength(2);
  });

  it("delivers a message once however often it is sent with the same key", async () => {
    for (const answers of [{}, { ...RUNNING, "agent_conversation.steer_turn": STEER_REFUSED }]) {
      const f = chatBackend(answers);
      const first = await send(f);
      const writes = f.writes().length;
      expect(await send(f)).toEqual(first);
      expect(f.writes()).toHaveLength(writes);
    }
    const f = chatBackend();
    await send(f);
    await send(f, { idempotencyKey: "key-2" });
    const [one, two] = f.writes();
    expect(two.body.clientMessageId).not.toBe(one.body.clientMessageId);
  });

  it("queues a resent message whose earlier steer the provider refused before it was queued", async () => {
    const f = chatBackend({ ...RUNNING, "agent_conversation.steer_turn": STEER_REFUSED,
      "agent_conversation.enqueue_turn": new BackendTransportError("backend_transport_timeout") });
    expect((await send(f).catch((error) => error)).code).toBe("chat_input_uncertain");
    const resent = chatBackend({ "agent_conversation.inspect_input": (request) => request.body.clientMessageId
      .startsWith("dure-send-queued-") ? { input: null } : { input: { kind: "turn", receipt: { intent: f.writes()[0].body,
        state: "failed", providerReceipt: { errorCode: "steer_unsupported" } } } } });
    expect((await send(resent)).receipt.delivery).toBe("queued");
    expect(resent.writes().map((request) => request.operation)).toEqual(["agent_conversation.enqueue_turn"]);
  });

  it.each([
    ["a turn the provider has not confirmed", { "agent_conversation.start_turn": (request) =>
      ({ receipt: { intent: request.body, state: "uncertain" } }) }],
    ["a transport that broke after the write", { "agent_conversation.start_turn":
      new BackendTransportError("backend_transport_timeout") }],
    ["a receipt for another message", { "agent_conversation.start_turn": (request) =>
      ({ receipt: { intent: { ...request.body, clientMessageId: "other" }, state: "accepted" } }) }],
  ])("never reports %s as sent", async (_case, answers) => {
    const error = await send(chatBackend(answers)).catch((caught) => caught);
    expect(error).toBeInstanceOf(ChatInputError);
    expect(error.code).toBe("chat_input_uncertain");
    expect(error.message).toContain("delivery is uncertain and was not retried");
    expect(error.message).toContain("--idempotency-key key-1");
  });

  it("names the provider's reason when it did not take the message", async () => {
    const error = await send(chatBackend({ "agent_conversation.start_turn": (request) => ({ receipt: {
      intent: request.body, state: "failed", providerReceipt: { errorCode: "rate_limited", errorDetail: "try later" } } }) }))
      .catch((caught) => caught);
    expect(error.code).toBe("chat_input_failed");
    expect(error.message).toBe("agent-chat did not take the message (rate_limited: try later).");
  });

  it("says nothing was sent when the backend refused the write", async () => {
    const error = await send(chatBackend({ "agent_conversation.start_turn": refusal("agent_conversation_not_found") }))
      .catch((caught) => caught);
    expect(error.code).toBe("chat_input_refused");
    expect(error.message).toContain("Nothing was sent.");
  });

  it("writes nothing for an Agent without a chat conversation", async () => {
    const f = chatBackend({ "agent_conversation.inspect": { schemaVersion: 1, binding: null } });
    const error = await send(f).catch((caught) => caught);
    expect(error.code).toBe("chat_conversation_unavailable");
    expect(f.writes()).toEqual([]);
  });
});

/** sendToUnlistedTarget with a recording exact-Session writer. */
async function unlisted(target, args = [], f = chatBackend()) {
  const sendExactSession = vi.fn(async (sessionId) => ({ sessionId, receipt: { atomic: true } }));
  const opts = parseOpts([...args, "hello"]);
  const result = await sendToUnlistedTarget(target, "hello", opts, {
    backend: f.backend, requestBackend: f.requestBackend, sendExactSession,
  });
  return { ...result, sendExactSession, f };
}

describe("dure send to a target the app's Agent list does not name", () => {
  it("sends to a Chat agent's conversation by its Agent ID", async () => {
    const { agent, input, sendExactSession, f } = await unlisted("agent-chat");
    expect(agent).toEqual({ id: "agent-chat", name: "agent-chat" });
    expect(input.receipt).toEqual({ kind: "structured_chat", delivery: "sent" });
    expect(sendExactSession).not.toHaveBeenCalled();
    expect(f.writes()).toHaveLength(1);
  });

  it("never writes into a Chat runtime's Session; its Agent's conversation takes the text", async () => {
    const { input, sendExactSession, f } = await unlisted("claude-chat-relay", ["--workspace", "workspace-chat"]);
    expect(input.receipt.kind).toBe("structured_chat");
    expect(sendExactSession).not.toHaveBeenCalled();
    expect(f.requests.find((request) => request.operation === RESOLVE).body)
      .toEqual({ schemaVersion: 1, sessionId: "claude-chat-relay", workspaceId: "workspace-chat" });
  });

  it.each([
    ["a Session no Chat runtime runs in", "session-plain", undefined],
    ["a terminal Agent's Session on a backend that predates the Chat runtime report", "claude-chat-relay",
      { [RESOLVE]: (request) => ({ schemaVersion: 1, sessionId: request.body.sessionId, complete: true, agents: [] }) }],
    ["a terminal Agent's ID", "agent-terminal", { "agent_runtime.projection.inspect": (request) =>
      runtimeOf(request.body.agentId, "native_cli") }],
    ["a terminal Agent's Session while a chat runtime is starting", "session-terminal", { [RESOLVE]: (request) => ({
      schemaVersion: 1, sessionId: request.body.sessionId, complete: true, chatRuntime: { state: "unknown" },
      agents: [{ agentId: "agent-terminal", workspaceId: "workspace-1", bindingGeneration: 1 }] }) }],
  ])("writes to %s as an exact Session, as before", async (_case, target, answers) => {
    const { input, sendExactSession, f } = await unlisted(target, [], chatBackend(answers));
    expect(sendExactSession).toHaveBeenCalledTimes(1);
    expect(input.receipt).toEqual({ atomic: true });
    expect(f.writes()).toEqual([]);
  });

  it("leaves an exact Session's own failure to the exact-Session writer, which reported it", async () => {
    const exit = new Error("command exited with status 1");
    const sendExactSession = vi.fn(async () => { throw exit; });
    const f = chatBackend();
    await expect(sendToUnlistedTarget("session-plain", "hello", parseOpts(["hello"]), {
      backend: f.backend, requestBackend: f.requestBackend, sendExactSession,
    })).rejects.toBe(exit);
  });

  it("writes to an exact Session on a backend that cannot read Agent runtimes", async () => {
    const { sendExactSession, f } = await unlisted("session-plain", [], chatBackend({
      "agent_runtime.projection.inspect": new BackendTransportError("backend_transport_capability_missing") }));
    expect(sendExactSession).toHaveBeenCalledTimes(1);
    expect(f.requests.map((request) => request.operation)).toEqual(["agent_runtime.projection.inspect"]);
  });

  it("writes to an exact Session without asking a backend it cannot use", async () => {
    const f = chatBackend();
    const sendExactSession = vi.fn(async () => ({ receipt: {} }));
    await sendToUnlistedTarget("session-plain", "hello", parseOpts(["hello"]), {
      backend: { error: { code: "backend_profiles_config_missing" } }, requestBackend: f.requestBackend, sendExactSession,
    });
    expect(sendExactSession).toHaveBeenCalledTimes(1);
    expect(f.requests).toEqual([]);
  });

  it("sends nothing while a Chat runtime that may run in the Session is starting or stopping", async () => {
    const { refusal: refused, sendExactSession, f } = await unlisted("claude-chat-relay", [], chatBackend({
      [RESOLVE]: (request) => ({ schemaVersion: 1, sessionId: request.body.sessionId, complete: true, agents: [],
        chatRuntime: { state: "unknown" } }) }));
    expect(refused).toContain("cannot tell yet whether claude-chat-relay is its Session");
    expect(refused).toContain("Nothing was sent");
    expect(sendExactSession).not.toHaveBeenCalled();
    expect(f.writes()).toEqual([]);
  });

  it("sends nothing when the backend cannot say what the target is", async () => {
    const { refusal: refused, sendExactSession } = await unlisted("agent-chat", [], chatBackend({
      "agent_runtime.projection.inspect": new BackendTransportError("backend_transport_unavailable") }));
    expect(refused).toBe("Could not ask the backend what agent-chat is (backend_transport_unavailable). Nothing was sent.");
    expect(sendExactSession).not.toHaveBeenCalled();
  });

  it.each([["--no-enter"], ["--window-label", "main"]])("refuses %s, which only the app has, for a Chat agent", async (...flag) => {
    const { refusal: refused, f } = await unlisted("agent-chat", flag);
    expect(refused).toContain(`${flag[0]} `);
    expect(refused).toContain("Nothing was sent.");
    expect(f.writes()).toEqual([]);
  });
});

describe("the receipt of a send to an unlisted Chat agent", () => {
  async function receipt(args) {
    const stdout = vi.spyOn(process.stdout, "write").mockImplementation(() => true);
    vi.spyOn(process.stderr, "write").mockImplementation(() => true);
    const failures = [];
    const f = chatBackend();
    await runSendCommand(["agent-chat", ...args, "hello"], {
      parseOptions: parseOpts, loadRegistry: () => ({ agents: [] }), resolveAgent: (_registry, query) => query,
      sendDelivery: async () => null, fail: (message) => failures.push(message), environment: {},
      sendExactSession: vi.fn(), targetBackend: async () => f.backend, requestBackend: f.requestBackend,
    });
    expect(failures).toEqual([]);
    return { printed: stdout.mock.calls.join(""), sent: f.writes()[0].body.input };
  }

  it("names the conversation's delivery and keeps the dure send header", async () => {
    const { printed, sent } = await receipt([]);
    expect(printed).toContain("agent-chat chat · sent\n");
    expect(printed).not.toContain("PTY");
    expect(sent).toBe("[dure send · unregistered] hello");
  });

  it("reports the conversation receipt as JSON", async () => {
    const { printed } = await receipt(["--json"]);
    expect(JSON.parse(printed)).toEqual({ apiVersion: "dure.send/v1", ok: true,
      target: { agentId: "agent-chat", sessionId: "claude-chat-conversation" },
      receipt: { kind: "structured_chat", delivery: "sent" } });
  });
});
