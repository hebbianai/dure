import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";
import { BackendTransportError } from "../cli/lib/backend-transport.mjs";
import { chatInputObserver, sendTrackedChatInput } from "../cli/lib/chat-input-tracking.mjs";
import { DELIVER_INPUT_CAPABILITY, READ, chatInputIds, sendChatInput } from "../cli/lib/chat-input.mjs";
import { SendFailure } from "../cli/lib/send-failure.mjs";
import { readMessageTracking } from "../cli/lib/tracked-message.mjs";
import { binding, refusal, sendBackend } from "./fixtures/send-backend.mjs";

// `dure send` to a Chat agent whose backend decides where the input goes
// (agent_conversation.deliver_input, #2133). The path to an older backend is
// in dure-cli-send-chat.test.mjs.

const DELIVER = "agent_conversation.deliver_input";
const INSPECT_INPUT = "agent_conversation.inspect_input";
const LOST = new BackendTransportError("backend_transport_timeout");
const RUNNING = { turnId: "turn-9", clientMessageId: "prompt-9" };

const homes = [];
afterEach(() => {
  for (const home of homes.splice(0)) fs.rmSync(home, { recursive: true, force: true });
});

const delivering = (options = {}) => sendBackend({ delivers: true, ...options });

/** Sends "hello" with a key, and what the send did while it checked. */
function sender(f, overrides = {}) {
  const pause = vi.fn(async () => {});
  const checking = vi.fn();
  const send = (more = {}) => sendChatInput({ agentId: "agent-chat", text: "hello", idempotencyKey: "key-1", now: () => 7,
    backend: f.backend, requestBackend: f.requestBackend, pause, checking, ...overrides, ...more });
  return { send, pause, checking };
}

/** `f`, whose answers to the first `times` deliveries are lost after it took them. */
function losing(f, times) {
  const request = f.requestBackend;
  f.requestBackend = async (...args) => {
    const response = await request(...args);
    if (args[1].operation === DELIVER && (times -= 1) >= 0) throw LOST;
    return response;
  };
  return f;
}

/** An answer of `delivery` for the input asked about, kept as `receipt`. */
const answering = (delivery, { kind = "turn", intent = {}, ...receipt } = {}) => ({ body }) =>
  ({ schemaVersion: 1, delivery, input: { kind, receipt: { intent: { ...body, ...intent }, ...receipt } } });

describe("chat input to a backend that delivers it", () => {
  it.each([
    ["a new turn", {}, "sent", ""],
    ["the running turn", { timeline: { rows: [], activeTurn: RUNNING } }, "steered", ""],
    ["the queue", { queues: "" }, "queued", ""],
    ["the queue after a refused steer", { queues: "-queued" }, "queued", "-queued"],
  ])("asks once, and reports that it went to %s", async (_case, options, delivery, suffix) => {
    const f = delivering(options);
    const { send, checking } = sender(f);
    const input = await send();
    const [asked] = f.writes();
    expect(f.writes()).toHaveLength(1);
    expect(asked).toMatchObject({ operation: DELIVER, requiredCapabilities: [DELIVER_INPUT_CAPABILITY] });
    // It names no runtime, and never says that the person wrote it (#2239).
    expect(asked.body).toEqual({ schemaVersion: 1, interactionSessionId: "claude-chat-conversation",
      ...chatInputIds("key-1").direct, input: "hello", requestedAtMs: 7 });
    expect(asked).not.toHaveProperty("inputOrigin");
    expect(input).toEqual({ agentId: "agent-chat", sessionId: "claude-chat-conversation", enter: true, byteLength: 6,
      sentAtMs: 7, receipt: { kind: "structured_chat", delivery, inputId: `${asked.body.clientMessageId}${suffix}` } });
    // Where the input goes is not this client's to read.
    expect(f.operations()).not.toContain("agent_conversation.read");
    expect(checking).not.toHaveBeenCalled();

    expect(await send()).toEqual(input);
    expect(f.inputs.size).toBe(1);
  });

  it.each(["codex", "opencode"])("sends no provider command to a %s Chat, which would read it as a message", async (providerId) => {
    const f = delivering({ answers: { "agent_conversation.inspect": { schemaVersion: 1, binding: { ...binding, providerId } } } });
    await expect(sender(f).send({ text: "/model opus" })).rejects.toMatchObject({
      code: "dure_send_target_unavailable", deliveryState: "not_sent",
      message: `agent-chat runs in a ${providerId} Chat, which has no provider commands: the agent would read /model as a message, not run it. Nothing was sent.` });
    expect(f.writes()).toEqual([]);
    await sender(f).send({ text: "/tmp/model is ready" });
    expect(f.writes()).toHaveLength(1);
  });

  it("gives a Claude Chat a provider command also during a turn, which it runs itself", async () => {
    const f = delivering({ timeline: { rows: [], activeTurn: RUNNING } });
    expect((await sender(f).send({ text: "/compact" })).receipt.delivery).toBe("steered");
  });

  it("calls input that waits for its provider's relaunch queued, and says that the provider is gone", async () => {
    const f = delivering({ answers: { [DELIVER]: answering("relaunching", { kind: "queued", state: "queued" }) } });
    const input = await sender(f).send();
    expect(input).toMatchObject({ providerGone: true, receipt: { delivery: "queued" } });
    // The receipt a sender prints stays the conversation's own.
    expect(input.receipt).toEqual({ kind: "structured_chat", delivery: "queued", inputId: f.writes()[0].body.clientMessageId });
  });

  it("gives every send without a key an ID of its own, and looks for no earlier one", async () => {
    const f = delivering({ queues: "" });
    const { send } = sender(f, { idempotencyKey: undefined });
    await send();
    await send();
    expect(f.inputs.size).toBe(2);
    expect(f.operations()).not.toContain(INSPECT_INPUT);
  });

  it("does not deliver again what an earlier dure queued under its own second ID", async () => {
    const f = delivering();
    const older = sendBackend({ timeline: { rows: [], activeTurn: { ...RUNNING } }, answers: {
      "agent_conversation.steer_turn": { recordedRefusal: { code: "agent_conversation_steer_unsupported",
        receipt: { state: "failed" } } } } });
    const { receipt } = await sender(older).send();
    expect(receipt.inputId).toBe(chatInputIds("key-1").queued.clientMessageId);
    for (const [id, input] of older.inputs) f.inputs.set(id, input);
    expect((await sender(f).send()).receipt).toEqual(receipt);
    f.inputs.get(receipt.inputId).receipt.state = "canceled";
    await expect(sender(f).send()).rejects.toMatchObject({ code: "chat_input_withdrawn", deliveryState: "not_sent" });
    expect(f.writes()).toEqual([]);
  });

  it.each(["uncertain", "failed"])("reads an unconfirmed attempt after withdrawal under an older queue ID (%s)", async (state) => {
    const f = delivering();
    const id = chatInputIds("key-1").queued.clientMessageId;
    f.inputs.set(id, { kind: "turn", receipt: { state, intent: { interactionSessionId: binding.interactionSessionId,
      clientMessageId: id, turnId: "cloud-attempt", input: "hello" },
      ...(state === "failed" && { providerReceipt: { errorCode: "agent_conversation_turn_unconfirmed" } }) } });
    await expect(sender(f).send()).rejects.toMatchObject({ code: "chat_input_uncertain", deliveryState: "outcome_unknown",
      message: expect.stringContaining("delivery is uncertain") });
    expect(f.writes()).toEqual([]);
  });

  it("checks under the same ID when the answer is lost, and then says where the message is", async () => {
    const f = losing(delivering(), 2);
    const { send, pause, checking } = sender(f);
    expect((await send()).receipt.delivery).toBe("sent");
    expect(new Set(f.writes().map(({ body }) => body.clientMessageId)).size).toBe(1);
    expect(f.writes()).toHaveLength(3);
    expect(f.inputs.size).toBe(1);
    expect(pause).toHaveBeenCalledTimes(2);
    expect(checking).toHaveBeenCalledTimes(1);
  });

  it("says what it is doing while it checks", async () => {
    const written = vi.spyOn(process.stderr, "write").mockReturnValue(true);
    try {
      await sender(losing(delivering(), 1)).send({ checking: undefined });
      expect(written.mock.calls).toEqual([["Checking whether agent-chat has the message.\n"]]);
    } finally {
      written.mockRestore();
    }
  });

  it.each([
    ["every answer was lost", LOST],
    ["the store could not say", refusal("agent_conversation_store_failed")],
    ["the answer is for another conversation", answering("started", { state: "accepted",
      intent: { interactionSessionId: "other" } })],
    ["the answer is for other text", answering("started", { state: "accepted", intent: { input: "other" } })],
    ["the answer names a delivery this dure does not know", answering("teleported", { state: "accepted" })],
  ])("never calls a message sent when %s, and names the key that checks it", async (_case, answer) => {
    const f = delivering({ answers: { [DELIVER]: answer } });
    const error = await sender(f).send().catch((caught) => caught);
    expect(error).toBeInstanceOf(SendFailure);
    expect(error).toMatchObject({ code: "chat_input_uncertain", deliveryState: "outcome_unknown" });
    // An input its last backend left unconfirmed stays so, however often it
    // is asked about: only the conversation says whether the agent has it.
    expect(error.message).toContain("delivery is uncertain and stayed so when Dure checked. Read it with dure transcript " +
      "agent-chat before sending again with --idempotency-key key-1.");
    expect(new Set(f.writes().map(({ body }) => body.clientMessageId)).size).toBe(1);
  });

  it.each(["uncertain", "failed"])("says to send again without the key when the message's turn ended without a " +
    "confirmation (%s)", async (state) => {
    const f = delivering({ answers: { [DELIVER]: answering("unconfirmed", { state }) } });
    const error = await sender(f).send().catch((caught) => caught);
    expect(error).toBeInstanceOf(SendFailure);
    expect(error).toMatchObject({ code: "chat_input_uncertain", deliveryState: "outcome_unknown" });
    // Asked again under the same key, the backend gives this answer again.
    expect(error.message).toContain("delivery is uncertain and stayed so when Dure checked. Read dure transcript " +
      "agent-chat to see whether the agent answered it; the message shows there either way. If it did not, send it " +
      "again without --idempotency-key: the same key gets this answer again.");
    expect(error.message).not.toContain("key-1");
    expect(new Set(f.writes().map(({ body }) => body.clientMessageId)).size).toBe(1);
  });

  const same = (response) => response;
  it.each([
    // Its provider may still confirm it under this key.
    ["is still being handed the message", "prepared", same],
    // Its cloud may hold a message this conversation does not show (#4205, #4324).
    ["runs in a cloud", "failed", (response) => ({ ...response, result: { ...response.result, place: { kind: "cloud" } } })],
    ["could not be asked where it runs", "failed", () => { throw LOST; }],
  ])("keeps the key's advice for a message never confirmed whose agent %s", async (_, state, reading) => {
    const f = delivering({ answers: { [DELIVER]: answering("unconfirmed", { state }) } });
    const request = f.requestBackend;
    f.requestBackend = async (...args) => {
      const response = await request(...args);
      return args[1].operation === READ ? reading(response) : response;
    };
    const error = await sender(f).send().catch((caught) => caught);
    expect(error).toMatchObject({ code: "chat_input_uncertain", deliveryState: "outcome_unknown" });
    expect(error.message).toContain("delivery is uncertain and stayed so when Dure checked. Read it with dure transcript " +
      "agent-chat before sending again with --idempotency-key key-1.");
  });

  it.each(["backend_busy", "agent_conversation_not_found"])(
    "does not call a message unsent when its answer was lost and the check is refused with %s", async (code) => {
      let asked = 0;
      const f = delivering({ answers: { [DELIVER]: () => ((asked += 1) === 1 ? LOST : refusal(code)) } });
      const error = await sender(f).send().catch((caught) => caught);
      expect(error).toMatchObject({ code: "chat_input_uncertain", deliveryState: "outcome_unknown" });
    });

  it.each([
    ["agent_conversation_runtime_unavailable", "chat_input_refused", "Nothing was sent."],
    ["agent_conversation_conflict", "idempotency_conflict", "This key belongs to a different Chat message. Nothing was sent."],
  ])("believes %s after a lost answer, since the backend looked the message up", async (code, reported, message) => {
    let asked = 0;
    const f = delivering({ answers: { [DELIVER]: () => ((asked += 1) === 1 ? LOST : refusal(code)) } });
    const error = await sender(f).send().catch((caught) => caught);
    expect(error).toMatchObject({ code: reported, deliveryState: "not_sent", message: expect.stringContaining(message) });
    expect(f.writes()).toHaveLength(2);
  });

  it.each(["backend_busy", "agent_conversation_not_found", "agent_conversation_request_invalid",
    "agent_conversation_runtime_unavailable"])("says nothing was sent, at once, when the backend refuses with %s", async (code) => {
    const f = delivering({ answers: { [DELIVER]: refusal(code) } });
    const { send, pause } = sender(f);
    await expect(send()).rejects.toMatchObject({ code: "chat_input_refused", deliveryState: "not_sent" });
    expect(f.writes()).toHaveLength(1);
    expect(pause).not.toHaveBeenCalled();
  });

  it("names the provider's reason when it refused the turn, and delivers nothing under that key again", async () => {
    const f = delivering({ answers: { [DELIVER]: answering("refused", { state: "failed",
      providerReceipt: { errorCode: "usage_limit", errorDetail: "resets at 18:00" } }) } });
    const error = await sender(f).send().catch((caught) => caught);
    expect(error).toMatchObject({ code: "chat_input_failed", deliveryState: "not_sent",
      message: "agent-chat did not take the message (usage_limit: resets at 18:00)." });
    expect(f.writes()).toHaveLength(1);
  });

  it("says that a message taken back from the queue was not sent again", async () => {
    const f = delivering({ answers: { [DELIVER]: answering("withdrawn", { kind: "queued", state: "canceled" }) } });
    const error = await sender(f).send().catch((caught) => caught);
    expect(error).toMatchObject({ code: "chat_input_withdrawn", deliveryState: "not_sent" });
    expect(error.message).toContain("Send it without --idempotency-key");
  });

  it("refuses a key that belongs to other text, and delivers nothing", async () => {
    const f = delivering();
    const { send } = sender(f);
    await send();
    await expect(send({ text: "other" })).rejects.toMatchObject({ code: "idempotency_conflict", deliveryState: "not_sent" });
    expect([...f.inputs.values()].map(({ receipt }) => receipt.intent.input)).toEqual(["hello"]);
  });

  it.each(["recovering", "backend_busy", "backend_request_deadline_exceeded"])(
    "retries a %s retry_same refusal with the same message ID and delivers once", async (code) => {
      const retrySame = new BackendTransportError("backend_transport_remote_error", {
        details: { code, disposition: "retry_same" },
      });
      let remaining = 2;
      const f = delivering();
      const baseRequest = f.requestBackend;
      f.requestBackend = async (profile, request, options) => {
        if (request.operation === DELIVER && remaining > 0) {
          remaining -= 1;
          f.requests.push(request);
          throw retrySame;
        }
        return baseRequest(profile, request, options);
      };
      const { send, pause } = sender(f);
      const result = await send();
      expect(result.receipt.delivery).toBe("sent");
      expect(f.writes()).toHaveLength(3);
      expect(new Set(f.writes().map(({ body }) => body.clientMessageId)).size).toBe(1);
      expect(f.inputs.size).toBe(1);
      expect(pause).toHaveBeenCalledTimes(2);
    });

  it("stops retrying retry_same refusals within the send's existing deadline and explains why", async () => {
    const retrySame = new BackendTransportError("backend_transport_remote_error", {
      details: { code: "recovering", disposition: "retry_same" },
    });
    const f = delivering({ answers: { [DELIVER]: retrySame } });
    let nowMs = 1_000;
    const seenDeadlines = [];
    const baseRequest = f.requestBackend;
    f.requestBackend = async (profile, request, options) => {
      seenDeadlines.push(options?.deadlineMs);
      nowMs += 100;
      return baseRequest(profile, request, options);
    };
    const pause = vi.fn(async (ms) => {
      nowMs += ms;
    });
    const backend = { ...f.backend, transportOptions: { deadlineMs: 1_500 } };
    const error = await sendChatInput({
      agentId: "agent-chat", text: "hello", idempotencyKey: "key-1", now: () => 7,
      clock: () => nowMs, backend, requestBackend: f.requestBackend, pause, checking: () => {},
    }).catch((caught) => caught);
    expect(error).toMatchObject({
      code: "chat_input_refused",
      deliveryState: "not_sent",
      message: "The backend is busy or starting. Nothing was sent. Sending again won't deliver it twice.",
    });
    // Never sleeps past the 1500 ms deadline (250 ms + 1000 ms fit, 3000 ms does not).
    expect(nowMs - 1_000).toBeLessThanOrEqual(1_500);
    expect(seenDeadlines.every((deadline) => deadline <= 1_500)).toBe(true);
    expect(pause.mock.calls.map(([ms]) => ms)).toEqual([250]);
  });

  describe("while the backend starts, up to the send's deadline (#3099)", () => {
    const forNow = (code) => new BackendTransportError("backend_transport_remote_error",
      { details: { code, disposition: "retry_same" } });
    /** `f`, refusing `operation` with each of `refusals` first, and the
     * deadline each request of it was given. */
    const refusing = (f, operation, refusals) => {
      const request = f.requestBackend;
      const deadlines = [];
      f.requestBackend = async (profile, asked, options) => {
        if (asked.operation !== operation) return request(profile, asked, options);
        deadlines.push(options?.deadlineMs);
        if (refusals.length) {
          f.requests.push(asked);
          throw refusals.shift();
        }
        return request(profile, asked, options);
      };
      return deadlines;
    };
    /** A send whose deadline is `deadlineMs`, on a clock its pauses move. */
    const within = (f, deadlineMs) => {
      let at = 1_000;
      const pause = vi.fn(async (ms) => { at += ms; });
      const send = () => sendChatInput({ agentId: "agent-chat", text: "hello", idempotencyKey: "key-1", now: () => 7,
        clock: () => at, backend: { ...f.backend, transportOptions: { deadlineMs } },
        requestBackend: f.requestBackend, pause, checking: () => {} });
      return { send, pause };
    };

    it("asks again past three tries under the same ID, and delivers once", async () => {
      const f = delivering();
      refusing(f, DELIVER, Array.from({ length: 6 }, () => forNow("recovering")));
      const { send, pause } = within(f, 30_000);
      expect((await send()).receipt.delivery).toBe("sent");
      expect(pause.mock.calls.map(([ms]) => ms)).toEqual([250, 1_000, 3_000, 3_000, 3_000, 3_000]);
      expect(f.writes()).toHaveLength(7);
      expect(new Set(f.writes().map(({ body }) => body.clientMessageId)).size).toBe(1);
      expect(f.inputs.size).toBe(1);
    });

    it("asks a read again past three tries too", async () => {
      const f = delivering();
      refusing(f, "agent_conversation.inspect", Array.from({ length: 5 }, () => forNow("backend_request_deadline_exceeded")));
      const { send } = within(f, 30_000);
      expect((await send()).receipt.delivery).toBe("sent");
      expect(f.operations().filter((operation) => operation === "agent_conversation.inspect")).toHaveLength(6);
    });

    it("stops before a pause would pass the deadline, gives each try what is left, and says why", async () => {
      const f = delivering();
      const deadlines = refusing(f, DELIVER, Array.from({ length: 20 }, () => forNow("recovering")));
      const { send, pause } = within(f, 10_000);
      await expect(send()).rejects.toMatchObject({ code: "chat_input_refused", deliveryState: "not_sent",
        message: "The backend is busy or starting. Nothing was sent. Sending again won't deliver it twice." });
      // 250 + 1000 + 3000 + 3000 ms; one more 3 s pause would pass the 10 s.
      expect(pause.mock.calls.map(([ms]) => ms)).toEqual([250, 1_000, 3_000, 3_000]);
      expect(deadlines).toEqual([10_000, 9_750, 8_750, 5_750, 2_750]);
      expect(f.inputs.size).toBe(0);
    });

    it("does not ask again for a refusal that says what the request is, marked retry_same or not", async () => {
      const f = delivering();
      refusing(f, "agent_conversation.inspect", [forNow("agent_conversation_store_failed")]);
      const { send, pause } = within(f, 30_000);
      await expect(send()).rejects.toMatchObject({ code: "chat_conversation_unreadable", deliveryState: "not_sent",
        message: "Could not read the conversation of agent-chat (agent_conversation_store_failed). Nothing was sent." });
      expect(pause).not.toHaveBeenCalled();
    });
  });

  it("explains that the backend is busy or starting when deadline_exceeded persists", async () => {
    const deadlineExceeded = new BackendTransportError("backend_transport_remote_error", {
      details: { code: "backend_request_deadline_exceeded", disposition: "retry_same" },
    });
    const f = delivering({ answers: { [DELIVER]: deadlineExceeded } });
    const { send, pause } = sender(f);
    const error = await send().catch((caught) => caught);
    expect(error).toMatchObject({ code: "chat_input_uncertain", deliveryState: "outcome_unknown" });
    expect(error.message).toContain("The backend is busy or starting (backend_request_deadline_exceeded).");
    expect(error.message).toContain("Sending again with --idempotency-key key-1 won't deliver it twice.");
    expect(pause).toHaveBeenCalledTimes(3);
  });

  describe("with --track", () => {
    /** A tracked send, and what its tracking file then reads. */
    const track = (f, more = {}) => {
      const home = fs.mkdtempSync(path.join(os.tmpdir(), "dure-chat-deliver-"));
      homes.push(home);
      return sendTrackedChatInput({ agentId: "agent-chat", text: "hello", backend: f.backend,
        requestBackend: f.requestBackend, environment: { DURE_HOME: home }, now: () => 1_000,
        pause: async () => {}, checking: () => {}, ...more });
    };
    const observed = (f, tracking) =>
      chatInputObserver(tracking, { requestBackend: f.requestBackend, now: () => 1_000 })({ backend: f.backend });

    it.each([["", "direct"], ["-queued", "queued"]])(
      "finds a message queued under its ID%s by the file written before it was sent", async (queues, name) => {
        const f = delivering({ queues });
        const { receipt } = await track(f);
        const tracking = readMessageTracking(receipt.receiptPath);
        expect(receipt).toMatchObject({ delivery: "queued", inputId: tracking.messageIds[name] });
        expect(tracking.cursor).toEqual({ epoch: "timeline-1", sequence: 0 });
        expect(await observed(f, tracking)).toMatchObject({ receipt: { inputId: receipt.inputId, state: "queued" } });
      });

    it("keeps the file, which says how to read the message, while the outcome is unknown", async () => {
      const f = losing(delivering(), Infinity);
      const error = await track(f).catch((caught) => caught);
      expect(error).toMatchObject({ code: "chat_input_uncertain", deliveryState: "outcome_unknown" });
      expect(error.message).toContain(`dure wait --message ${JSON.stringify(error.receiptPath)} --timeout 0 --json`);
      expect(await observed(f, readMessageTracking(error.receiptPath))).toMatchObject({ receipt: { state: "reached" } });
    });
  });
});

it("refuses private cloud input without retrying or echoing it", async () => {
  const error = refusal("cloud_task_private");
  error.details.findings = [{ kind: "email", line: 2, value: "hidden-marker" }];
  const f = delivering({ answers: { [DELIVER]: error } });
  await expect(sender(f).send()).rejects.toMatchObject({
    code: "chat_input_refused", deliveryState: "not_sent",
    message: "This message wasn't sent to Claude's cloud. Line 2 has an email address. Change it and send it again. Only a person can send it as it is, in Dure.",
  });
  expect(f.writes()).toHaveLength(1);
});

it("says nothing was sent while the project's redaction rules can't be read", async () => {
  const f = delivering({ answers: { [DELIVER]: refusal("project_redaction_unreadable") } });
  await expect(sender(f).send()).rejects.toMatchObject({
    code: "chat_input_refused", deliveryState: "not_sent",
    message: "This project's redaction rules can't be read. Nothing was sent. Repair or clear them, then send it again.",
  });
  expect(f.writes()).toHaveLength(1);
});
