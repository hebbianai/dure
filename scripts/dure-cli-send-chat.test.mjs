import { afterEach, describe, expect, it, vi } from "vitest";
import { BackendTransportError, createBackendTransportRequest } from "../cli/lib/backend-transport.mjs";
import { sendChatInput } from "../cli/lib/chat-input.mjs";
import { SendFailure } from "../cli/lib/send-failure.mjs";
import { STEER_REFUSED, binding, recordedRefusal, refusal, sendBackend } from "./fixtures/send-backend.mjs";

afterEach(() => vi.restoreAllMocks());

const RUNNING = { "agent_conversation.read": { read: { type: "page", page: { activeTurn: { turnId: "turn-9" } } } } };
const CONFLICT = refusal("agent_conversation_conflict");
/** A failure as Claude's driver reports it through the backend. */
const claudeFailure = (reason) => ({ state: "failed",
  providerReceipt: { errorCode: "claude_dch1", errorDetail: `dure_claude_timeline_bridge_remote_${reason}` } });
const chatBackend = (answers) => sendBackend({ answers });

const send = (f, overrides = {}) => sendChatInput({
  agentId: "agent-chat", text: "hello", idempotencyKey: "key-1", now: () => 7,
  backend: f.backend, requestBackend: f.requestBackend, ...overrides,
});

describe("chat input through the backend's conversation", () => {
  it("starts a turn when none runs, and only an accepted receipt counts as sent", async () => {
    const f = chatBackend();
    const input = await send(f);
    const [start] = f.writes();
    expect(input).toEqual({ agentId: "agent-chat", sessionId: "claude-chat-conversation", enter: true,
      byteLength: 6, receipt: { kind: "structured_chat", delivery: "sent", inputId: start.body.clientMessageId } });
    expect(start).toMatchObject({ operation: "agent_conversation.start_turn",
      requiredCapabilities: ["agent_conversation.start_turn"],
      body: { schemaVersion: 1, interactionSessionId: "claude-chat-conversation", runtime: binding.runtime,
        input: "hello", requestedAtMs: 7 } });
    expect(start.body.turnId).toMatch(/^dure-send-turn-[0-9a-f]{32}$/);
    expect(start.body.clientMessageId).toMatch(/^dure-send-[0-9a-f]{32}$/);
    expect(f.writes()).toHaveLength(1);
  });

  it("never says the message is the person's own, whoever runs it (#2239)", async () => {
    // A new turn, a steer, and a message queued at a turn boundary.
    for (const answers of [{}, RUNNING, { "agent_conversation.start_turn": CONFLICT }]) {
      const f = chatBackend(answers);
      await send(f);
      expect(f.writes().length).toBeGreaterThan(0);
      for (const write of f.writes()) {
        expect(write).not.toHaveProperty("inputOrigin");
        expect(write.requiredCapabilities).not.toContain("agent_conversation.person_input.v1");
      }
    }
    // The CLI's envelope has no member for it at all.
    const { request } = createBackendTransportRequest({
      id: "local", transport: { kind: "local" }, deadlineMs: 1000,
      expected: { backendId: "backend-1", generation: "local-v1-generation",
        protocol: { minimum: { major: 1, minor: 0 }, maximum: { major: 1, minor: 0 } },
        capabilities: ["agent_conversation.start_turn", "agent_conversation.person_input.v1"] },
    }, { operation: "agent_conversation.start_turn", body: {}, inputOrigin: "person",
      requiredCapabilities: ["agent_conversation.start_turn"] });
    expect(request).not.toHaveProperty("inputOrigin");
  });

  it("steers the running turn", async () => {
    const f = chatBackend({ "agent_conversation.read": { read: { type: "page", page: { activeTurn: { turnId: "turn-9" } } } } });
    expect((await send(f)).receipt.delivery).toBe("steered");
    expect(f.writes()).toMatchObject([{ operation: "agent_conversation.steer_turn", body: { turnId: "turn-9" } }]);
  });

  it.each([
    ["a provider that cannot steer", { ...RUNNING, "agent_conversation.steer_turn": STEER_REFUSED }],
    ["a provider that exited", { "agent_conversation.start_turn": refusal("agent_conversation_runtime_unavailable") }],
    // A turn starts or ends between the read that chose a new turn or a steer
    // and the write; the queue starts the next turn (#1867).
    ["a turn that started before the new turn was written", { "agent_conversation.start_turn": CONFLICT }],
    ["a running turn that ended before the steer was written", { ...RUNNING, "agent_conversation.steer_turn": CONFLICT }],
    ["a running turn its provider had already ended", { ...RUNNING, "agent_conversation.steer_turn":
      recordedRefusal("agent_conversation_provider_failed", claudeFailure("turn_not_running")) }],
  ])("queues the message for %s, changing IDs only after a recorded steer", async (_case, answers) => {
    const f = chatBackend(answers);
    const { receipt } = await send(f);
    expect(receipt.delivery).toBe("queued");
    const [first, queued] = f.writes();
    expect(receipt.inputId).toBe(queued.body.clientMessageId);
    expect(queued.operation).toBe("agent_conversation.enqueue_turn");
    if (answers[first.operation]?.recordedRefusal) {
      expect(queued.body.clientMessageId).toMatch(/^dure-send-queued-[0-9a-f]{32}$/);
      expect(queued.body.turnId).toMatch(/^dure-send-queued-turn-[0-9a-f]{32}$/);
      expect(queued.body.clientMessageId).not.toBe(first.body.clientMessageId);
    } else {
      expect(queued.body.clientMessageId).toBe(first.body.clientMessageId);
      expect(queued.body.turnId).toMatch(/^dure-send-turn-[0-9a-f]{32}$/);
    }
    expect(f.writes()).toHaveLength(2);
  });

  it("cannot queue a second copy when a same-key send starts a turn during this send", async () => {
    const f = chatBackend({ "agent_conversation.steer_turn": refusal("agent_conversation_steer_unsupported") });
    let winner;
    const requestBackend = async (profile, request) => {
      if (request.operation === "agent_conversation.read") winner = await send(f);
      return f.requestBackend(profile, request);
    };
    const overlapping = await send(f, { requestBackend });
    expect(f.inputs.size).toBe(1);
    expect(overlapping).toEqual(winner);
  });

  it("returns the winning receipt when another send lands just before enqueue", async () => {
    const answers = { "agent_conversation.start_turn": CONFLICT };
    const f = chatBackend(answers);
    let winner;
    const requestBackend = async (profile, request) => {
      if (request.operation === "agent_conversation.enqueue_turn") {
        delete answers["agent_conversation.start_turn"];
        winner = await send(f);
      }
      return f.requestBackend(profile, request);
    };
    const overlapping = await send(f, { requestBackend });
    expect(f.inputs.size).toBe(1);
    expect(overlapping).toEqual(winner);
  });

  it("delivers a message once however often it is sent with the same key", async () => {
    for (const answers of [{}, { ...RUNNING, "agent_conversation.steer_turn": STEER_REFUSED },
      { "agent_conversation.start_turn": CONFLICT }]) {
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
    ["a receipt for another conversation", { "agent_conversation.start_turn": (request) =>
      ({ receipt: { intent: { ...request.body, interactionSessionId: "other" }, state: "accepted" } }) }],
    ["a receipt for different text", { "agent_conversation.start_turn": (request) =>
      ({ receipt: { intent: { ...request.body, input: "other" }, state: "accepted" } }) }],
    ["a receipt for another message", { "agent_conversation.start_turn": (request) =>
      ({ receipt: { intent: { ...request.body, clientMessageId: "other" }, state: "accepted" } }) }],
  ])("never reports %s as sent", async (_case, answers) => {
    const error = await send(chatBackend(answers)).catch((caught) => caught);
    expect(error).toBeInstanceOf(SendFailure);
    expect(error.code).toBe("chat_input_uncertain");
    expect(error.deliveryState).toBe("outcome_unknown");
    expect(error.message).toContain("delivery is uncertain and was not retried");
    expect(error.message).toContain("--idempotency-key key-1");
  });

  it("reports the outcome as uncertain, not queued, when the backend refused a write it had recorded", async () => {
    // The runtime changed after the turn was recorded: the provider may have it.
    const f = chatBackend({ "agent_conversation.start_turn": recordedRefusal("agent_conversation_conflict",
      { state: "prepared" }) });
    expect((await send(f).catch((error) => error)).code).toBe("chat_input_uncertain");
    expect(f.writes()).toHaveLength(1);
  });

  it("reports nothing sent when a busy backend blocks the check after an unsupported steer", async () => {
    let refused = false;
    const f = chatBackend({ ...RUNNING,
      "agent_conversation.steer_turn": () => { refused = true; return refusal("agent_conversation_steer_unsupported"); },
      "agent_conversation.inspect_input": () => refused ? refusal("backend_busy") : { input: null },
    });
    await expect(send(f)).rejects.toMatchObject({ deliveryState: "not_sent", message: expect.stringContaining("busy") });
    expect(f.inputs.size).toBe(0);
    expect(f.writes()).toHaveLength(1);
  });

  it("does not report a refused write as nothing sent when what the conversation kept cannot be read", async () => {
    let wrote = false;
    const f = chatBackend({
      "agent_conversation.start_turn": () => { wrote = true; return CONFLICT; },
      "agent_conversation.inspect_input": () => (wrote ? new BackendTransportError("backend_transport_timeout") : { input: null }),
    });
    const error = await send(f).catch((caught) => caught);
    expect(error.code).toBe("chat_input_uncertain");
    expect(error.message).toContain("--idempotency-key key-1");
    expect(f.writes()).toHaveLength(1);
  });

  it("says nothing was sent when the queue refused the message too", async () => {
    const error = await send(chatBackend({ "agent_conversation.start_turn": CONFLICT,
      "agent_conversation.enqueue_turn": CONFLICT })).catch((caught) => caught);
    expect(error.code).toBe("chat_input_refused");
    expect(error.message).toBe("The backend refused the message to agent-chat (agent_conversation_conflict). Nothing was sent.");
  });

  it("names the provider's reason when it did not take the message", async () => {
    const error = await send(chatBackend({ "agent_conversation.start_turn": (request) => ({ receipt: {
      intent: request.body, state: "failed", providerReceipt: { errorCode: "rate_limited", errorDetail: "try later" } } }) }))
      .catch((caught) => caught);
    expect(error.code).toBe("chat_input_failed");
    expect(error.message).toBe("agent-chat did not take the message (rate_limited: try later).");
    // The provider's words can't steer the terminal.
    const escaped = await send(chatBackend({ "agent_conversation.start_turn": (request) => ({ receipt: {
      intent: request.body, state: "failed",
      providerReceipt: { errorCode: "rate_limited", errorDetail: "\u001b[2Jtry\nlater" } } }) }))
      .catch((caught) => caught);
    expect(escaped.message).toBe("agent-chat did not take the message (rate_limited:  [2Jtry later).");
    const refused = await send(chatBackend({ "agent_conversation.start_turn": recordedRefusal(
      "agent_conversation_provider_failed", claudeFailure("query_busy")) }))
      .catch((caught) => caught);
    expect(refused.code).toBe("chat_input_failed");
    expect(refused.message).toBe(
      "agent-chat did not take the message (claude_dch1: dure_claude_timeline_bridge_remote_query_busy).");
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
