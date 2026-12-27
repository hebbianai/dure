import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import {
  LOGIN_CHECK_MS, PROMPT_HOLD_SETTLE_MS, chatInputObserver, sendTrackedChatInput,
} from "../cli/lib/chat-input-tracking.mjs";
import { readMessageTracking } from "../cli/lib/tracked-message.mjs";
import { collectWait, parseWaitArguments } from "../cli/lib/wait-command.mjs";
import {
  STEER_REFUSED, appendTimelineRow as append, promptState, refusal, sendBackend, turnEnded,
} from "./fixtures/send-backend.mjs";
import { hmuxSession } from "./lib/dure-session-test-fixture.mjs";

const homes = [];
afterEach(() => {
  for (const home of homes.splice(0)) fs.rmSync(home, { recursive: true, force: true });
});

/** A Chat agent's conversation on a backend without the app, and a clock. */
function conversation({ running, ...backend } = {}) {
  const home = fs.mkdtempSync(path.join(os.tmpdir(), "dure-chat-track-"));
  homes.push(home);
  const f = sendBackend({ ...backend, timeline: { rows: [], activeTurn: running ?? null } });
  const clock = { now: 1_000 };
  return { f, clock, environment: { DURE_HOME: home }, now: () => clock.now };
}

/** `dure send --track` to agent-chat, then the tracking its file keeps. */
async function trackedSend(c) {
  const input = await sendTrackedChatInput({ agentId: "agent-chat", text: "hello", backend: c.f.backend,
    requestBackend: c.f.requestBackend, environment: c.environment, now: c.now });
  return { input, tracking: readMessageTracking(input.receipt.receiptPath) };
}

/** `dure wait --message` on the tracking, observing once (--timeout 0) with one reader. */
function waiter(c, tracking, args = [], listSessions = undefined) {
  const queryMessage = chatInputObserver(tracking, { requestBackend: c.f.requestBackend, now: c.now,
    ...(listSessions ? { listSessions } : {}) });
  const options = parseWaitArguments(["--message", "/private/receipt.json", "--timeout", "0", ...args]);
  return () => collectWait(options, { backend: c.f.backend, tracking, queryMessage });
}

describe("dure wait --message on a tracked Chat input", () => {
  it("completes once the provider has had a sent message long enough to say it holds it, and did not", async () => {
    const c = conversation();
    const { input, tracking } = await trackedSend(c);
    const wait = waiter(c, tracking);
    const first = await wait();
    expect(first).toMatchObject({ state: "unknown", exitCode: 124, target: { agentId: "agent-chat",
      interactionSessionId: "claude-chat-conversation" }, observation: { kind: "chat_input",
      inputId: input.receipt.inputId, state: "reached" }, diagnostic: { reason: "chat_input_reached" } });
    c.clock.now += PROMPT_HOLD_SETTLE_MS;
    expect(await wait()).toMatchObject({ state: "completed", exitCode: 0, observation: { state: "taken_up" } });
  });

  it("completes at once when the turn a sent message started has completed", async () => {
    const c = conversation();
    const { input, tracking } = await trackedSend(c);
    append(c.f, turnEnded(input.receipt.inputId, "turn_completed"));
    c.f.timeline.activeTurn = null;
    expect(await waiter(c, tracking)()).toMatchObject({ state: "completed", observation: { state: "taken_up" } });
  });

  it("waits while the provider holds a steer behind other work, and completes when it takes it up", async () => {
    const c = conversation({ running: { turnId: "turn-9", clientMessageId: "prompt-9" } });
    const { input, tracking } = await trackedSend(c);
    expect(input.receipt.delivery).toBe("steered");
    append(c.f, promptState(input.receipt.inputId, "turn-9", "waiting"));
    c.clock.now += PROMPT_HOLD_SETTLE_MS;
    const wait = waiter(c, tracking);
    expect(await wait()).toMatchObject({ exitCode: 124, observation: { state: "held", turnId: "turn-9" },
      diagnostic: { reason: "chat_input_held",
        message: "agent-chat's provider has it and holds it behind other work, such as a long tool call." } });
    append(c.f, promptState(input.receipt.inputId, "turn-9", "started"));
    expect(await wait()).toMatchObject({ state: "completed", observation: { state: "taken_up" } });
  });

  it("counts time at the provider from dispatch even when the queue kept the original ID", async () => {
    const c = conversation({ answers: { "agent_conversation.start_turn": refusal("agent_conversation_conflict") } });
    const { input, tracking } = await trackedSend(c);
    expect(input.receipt).toMatchObject({ delivery: "queued", inputId: tracking.messageIds.direct });
    const queued = c.f.inputs.get(input.receipt.inputId);
    c.clock.now += PROMPT_HOLD_SETTLE_MS;
    queued.receipt.state = "dispatched";
    c.f.timeline.activeTurn = { turnId: queued.receipt.intent.turnId, clientMessageId: input.receipt.inputId };
    const wait = waiter(c, tracking);
    expect(await wait()).toMatchObject({ observation: { state: "reached" } });
    c.clock.now += PROMPT_HOLD_SETTLE_MS;
    expect(await wait()).toMatchObject({ observation: { state: "taken_up" } });
  });

  async function queuedSteer() {
    const c = conversation({ delivers: true, queues: "" });
    const { input, tracking } = await trackedSend(c);
    const id = input.receipt.inputId;
    const earlier = { turnId: "turn-earlier", clientMessageId: "prompt-earlier" };
    c.f.timeline.activeTurn = earlier;
    append(c.f, { ...earlier, body: { type: "lifecycle", state: "turn_started" } });
    const { receipt } = c.f.inputs.get(id);
    receipt.state = "dispatched";
    append(c.f, { turnId: earlier.turnId, clientMessageId: id, body: { type: "message", role: "user", markdown: "hello" } });
    return { c, tracking, earlier, receipt, id };
  }

  it("follows the inspected wait from the queue into another turn and clears it at take-up", async () => {
    const capability = "agent_conversation.inspect_input.wait.v1";
    const c = conversation({ delivers: true, queues: "", capabilities: [capability] });
    const { input, tracking } = await trackedSend(c);
    const id = input.receipt.inputId;
    const request = c.f.requestBackend;
    let reason = { kind: "turn" };
    c.f.requestBackend = async (...args) => {
      const answer = await request(...args);
      if (answer.result.input && args[1].requiredCapabilities.includes(capability)) answer.result.wait = reason;
      return answer;
    };
    const wait = waiter(c, tracking);
    expect((await wait()).observation.wait).toEqual(reason);
    const { receipt } = c.f.inputs.get(id);
    receipt.state = "dispatched";
    receipt.intent.turnId = "another-turn";
    c.f.timeline.activeTurn = { turnId: "another-turn", clientMessageId: "another-prompt" };
    reason = { kind: "not_taken_up" };
    expect((await wait()).observation).toMatchObject({ state: "held", turnId: "another-turn", wait: reason });
    reason = undefined;
    append(c.f, promptState(id, "another-turn", "started"));
    const end = await wait();
    expect(end.state).toBe("completed");
    expect(end.observation).not.toHaveProperty("wait");
  });

  it.each([true, false])("tracks a queued steer in the earlier input's turn (held: %s)", async (held) => {
    const { c, tracking, earlier, receipt, id } = await queuedSteer();
    const wait = waiter(c, tracking);
    c.clock.now += PROMPT_HOLD_SETTLE_MS;
    expect(await wait()).toMatchObject({ observation: { state: "reaching" } });
    c.clock.now += PROMPT_HOLD_SETTLE_MS;
    expect(await wait()).toMatchObject({ observation: { state: "reaching" } });
    receipt.intent.turnId = earlier.turnId;
    if (held) append(c.f, promptState(id, earlier.turnId, "waiting"));
    expect(await wait()).toMatchObject({ exitCode: 124,
      observation: { state: held ? "held" : "reached", turnId: earlier.turnId } });
    c.clock.now += PROMPT_HOLD_SETTLE_MS;
    expect(await wait()).toMatchObject({ observation: { state: held ? "held" : "taken_up", turnId: earlier.turnId } });
    append(c.f, turnEnded(earlier.clientMessageId, "turn_completed"));
    c.f.timeline.activeTurn = null;
    expect(await waiter(c, tracking)()).toMatchObject({ observation: held
      ? { state: "turn_ended", turnEnd: "turn_completed" } : { state: "taken_up" } });
  });

  it.each(["queued", "dispatched"])("follows a fallback already %s during inspection of a refused steer", async (state) => {
    const { c, tracking, earlier } = await queuedSteer();
    append(c.f, turnEnded(earlier.clientMessageId, "turn_completed"));
    c.f.timeline.activeTurn = null;
    const request = c.f.requestBackend;
    c.f.requestBackend = async (...args) => {
      const answer = await request(...args);
      const clientMessageId = tracking.messageIds.queued;
      if (!c.f.inputs.has(clientMessageId)) {
        c.f.inputs.set(clientMessageId, { kind: "queued", receipt: {
          state, intent: { turnId: "fallback", clientMessageId },
        } });
        if (state === "dispatched") append(c.f, turnEnded(clientMessageId, "turn_completed"));
      }
      return answer;
    };
    const wait = waiter(c, tracking);
    expect(await wait()).toMatchObject({ exitCode: 124, observation: { state: "reaching" } });
    expect(await wait()).toMatchObject({ observation: { state: state === "queued" ? "queued" : "taken_up",
      inputId: tracking.messageIds.queued } });
  });

  it("follows a queued message into the turn the queue starts for it", async () => {
    const c = conversation({ running: { turnId: "turn-9", clientMessageId: "prompt-9" },
      answers: { "agent_conversation.steer_turn": STEER_REFUSED } });
    const { input, tracking } = await trackedSend(c);
    expect(input.receipt).toMatchObject({ delivery: "queued", inputId: tracking.messageIds.queued });
    const wait = waiter(c, tracking);
    expect(await wait()).toMatchObject({ exitCode: 124, observation: { state: "queued" },
      diagnostic: { message: "Queued in agent-chat's conversation until a turn can take it." } });
    // The running turn ends; the queue starts the message's own turn.
    append(c.f, turnEnded("prompt-9", "turn_completed"));
    const queued = c.f.inputs.get(tracking.messageIds.queued);
    queued.receipt.state = "dispatched";
    c.f.timeline.activeTurn = { turnId: queued.receipt.intent.turnId, clientMessageId: tracking.messageIds.queued };
    expect(await wait()).toMatchObject({ observation: { state: "reached" } });
    append(c.f, turnEnded(tracking.messageIds.queued, "turn_completed"));
    c.f.timeline.activeTurn = null;
    expect(await wait()).toMatchObject({ state: "completed", observation: { state: "taken_up" } });
  });

  it("tells the queued sender why restarting stopped and how to resume without resending", async () => {
    const c = conversation({ answers: { "agent_conversation.start_turn": refusal("agent_conversation_conflict") } });
    const { tracking } = await trackedSend(c);
    const request = c.f.requestBackend;
    const queryMessage = chatInputObserver(tracking, { now: c.now, listSessions: async () => null,
      requestBackend: async (profile, message, options) => {
        if (message.operation === "agent_conversation.read" && message.body.limit > 1) {
          throw Object.assign(new Error("large history"), { code: "backend_transport_output_limit" });
        }
        return request(profile, message, options);
      } });
    const exit = (reason) => append(c.f, { body: { type: "lifecycle", state: "session_exited",
      detail: JSON.stringify({ reason }) } });
    exit("exit 143");
    const options = parseWaitArguments(["--message", "/private/receipt.json", "--timeout", "30"]);
    const parked = await collectWait(options, { backend: c.f.backend, tracking, queryMessage, now: c.now,
      pause: async () => {
        c.clock.now += LOGIN_CHECK_MS;
        exit("managed_provider_launch_failed: codex: thread/resume refused attempt 2");
      } });
    expect(parked.diagnostic).toBeUndefined();
    expect(parked).toMatchObject({ exitCode: 2, observation: { state: "queued" },
      error: { code: "wait_response_attention_required" } });
    expect(parked.error.message).toContain("agent-chat couldn't restart. Codex said: “thread/resume refused attempt 2”. " +
      "The message stays queued; don't send it again. Resume it with: dure runs resume agent-chat --confirm-restart");
    append(c.f, { body: { type: "lifecycle", state: "session_ready" } });
    c.clock.now += LOGIN_CHECK_MS;
    expect(await waiter(c, tracking)()).toMatchObject({ exitCode: 124, observation: { state: "queued" } });
  });

  describe("a queued message whose agent waits on its own login (#2662)", () => {
    /** A message queued behind a running turn, and the backend's listing of
     * its Sessions, whose Chat rows `rows` gives for the tracking. */
    async function queuedBehindLogin(rows) {
      const c = conversation({ running: { turnId: "turn-9", clientMessageId: "prompt-9" },
        answers: { "agent_conversation.steer_turn": STEER_REFUSED } });
      const { tracking } = await trackedSend(c);
      const listings = [];
      const listSessions = async (query) => {
        listings.push(query);
        const listed = rows(tracking);
        if (listed instanceof Error) throw listed;
        return { kind: "dure.sessions.list", sessions: listed.map((chatRuntime) => ({ chatRuntime })) };
      };
      return { c, tracking, listings, wait: waiter(c, tracking, [], listSessions) };
    }

    it("stops waiting and says the message stays queued until the account is signed in again", async () => {
      const { c, listings, wait } = await queuedBehindLogin((tracking) => [
        { agentId: "agent-chat", interactionSessionId: tracking.interactionSessionId, name: "fix-12",
          reasonCode: "codex_app_server_credential_unavailable" },
      ]);
      const sent = c.f.writes().length;
      const waited = await wait();
      expect(waited).toMatchObject({ state: "unknown", exitCode: 2, observation: { state: "queued",
        login: "codex_app_server_credential_unavailable" }, error: { code: "wait_response_attention_required" } });
      expect(waited.error.message).toBe("fix-12 is waiting for its account to be signed in again, so the message " +
        "stays queued until it is. The session's provider says nobody is signed in to its account. Do not resend " +
        "it: it runs once the agent can.");
      expect(listings).toEqual([expect.objectContaining({ action: "list", backend: c.f.backend, prioritized: [] })]);
      expect(c.f.writes()).toHaveLength(sent);
    });

    it.each([
      ["another conversation of the agent", (tracking) => [{ agentId: "agent-chat",
        interactionSessionId: `${tracking.interactionSessionId}-old`, reasonCode: "managed_provider_credential_stale" }]],
      ["another agent", (tracking) => [{ agentId: "agent-other", interactionSessionId: tracking.interactionSessionId,
        reasonCode: "managed_provider_credential_stale" }]],
      ["no reason", (tracking) => [{ agentId: "agent-chat", interactionSessionId: tracking.interactionSessionId,
        reasonCode: null }]],
      ["a listing that failed", () => new Error("backend_transport_timeout")],
    ])("keeps waiting on a queued message when the listing names %s", async (_case, rows) => {
      const { wait } = await queuedBehindLogin(rows);
      expect(await wait()).toMatchObject({ exitCode: 124, observation: { state: "queued" },
        diagnostic: { message: "Queued in agent-chat's conversation until a turn can take it." } });
    });

    it("reads the backend's own listing, Claude's code included, and a code only beside an error", async () => {
      const listed = (chatRuntime) => ({ schemaVersion: 1, complete: true, sessions: [hmuxSession(1, {
        provider_id: "claude", chatRuntime: { agentId: "agent-chat", name: "fix-12",
          interactionSessionId: "claude-chat-conversation", lifecycle: "running", activity: "waiting",
          attention: "error", attentionId: "login:claude_conversation_credential_stale:message-1",
          timelineEpoch: "timeline-1", turnCompletedSequence: "1", executionProfile: { kind: "provider_default" },
          reasonCode: "claude_conversation_credential_stale", ...chatRuntime } })] });
      const queued = async (chatRuntime) => {
        const c = conversation({ running: { turnId: "turn-9", clientMessageId: "prompt-9" },
          answers: { "agent_conversation.steer_turn": STEER_REFUSED, "sessions.list": listed(chatRuntime) } });
        const { tracking } = await trackedSend(c);
        return waiter(c, tracking)();
      };
      const waited = await queued({});
      expect(waited).toMatchObject({ state: "unknown", exitCode: 2,
        observation: { state: "queued", login: "managed_provider_credential_stale", name: "fix-12" },
        error: { code: "wait_response_attention_required" } });
      expect(waited.error.message).toContain("The session's account was registered again since the session started");
      // A login that can't be used for a check of its account's folder says
      // that check and what fixes it (#2662).
      const checked = await queued({ reasonCode: "managed_provider_credential_unavailable",
        reasonCheck: "credential_overlay_unwritable" });
      expect(checked).toMatchObject({ observation: { state: "queued", login: "managed_provider_credential_unavailable",
        check: "credential_overlay_unwritable" } });
      expect(checked.error.message).toContain("The session's account can't be used on this backend: Dure couldn't " +
        "write its settings files, so free some disk space or let the backend's user write in the account's folder. " +
        "Do not resend it");
      expect(await queued({ activity: "working", attention: "none", attentionId: undefined }))
        .toMatchObject({ exitCode: 124, observation: { state: "queued" } });
    });

    it("reads the listing again only after a while, and stops once it names the login", async () => {
      let reason = null;
      const { c, listings, wait } = await queuedBehindLogin((tracking) => [
        { agentId: "agent-chat", interactionSessionId: tracking.interactionSessionId, reasonCode: reason },
      ]);
      expect(await wait()).toMatchObject({ exitCode: 124, observation: { state: "queued" } });
      reason = "managed_provider_credential_stale";
      c.clock.now += LOGIN_CHECK_MS - 1;
      expect(await wait()).toMatchObject({ exitCode: 124, observation: { state: "queued" } });
      expect(listings).toHaveLength(1);
      c.clock.now += 1;
      expect(await wait()).toMatchObject({ state: "unknown", error: { code: "wait_response_attention_required",
        message: expect.stringContaining("agent-chat is waiting for its account to be signed in again") } });
      expect(listings).toHaveLength(2);
    });
  });

  it.each(["uncertain", "failed"])("keeps an unanswered queue attempt uncertain after withdrawal (%s)", async (state) => {
    const c = conversation({ delivers: true, queues: "" });
    const { input, tracking } = await trackedSend(c);
    const wait = waiter(c, tracking);
    expect(await wait()).toMatchObject({ observation: { state: "queued" } });
    const found = c.f.inputs.get(input.receipt.inputId);
    found.kind = "turn";
    found.receipt.state = state;
    if (state === "failed") found.receipt.providerReceipt = { errorCode: "agent_conversation_turn_unconfirmed" };
    expect(await wait()).toMatchObject({ state: "unknown", observation: { state: "uncertain" },
      error: { code: "wait_message_uncertain" } });
  });

  it.each([
    ["the queue canceled it", "Its conversation's queue dropped it before a turn took it up.", (c, tracking) => {
      c.f.inputs.get(tracking.messageIds.queued).receipt.state = "canceled";
    }],
    ["the provider dropped it", "The agent's provider dropped it without taking it up.", (c, tracking, input) => {
      c.f.inputs.get(tracking.messageIds.queued).receipt.state = "dispatched";
      append(c.f, promptState(input.receipt.inputId, "turn-9", "canceled"));
    }],
  ])("fails when %s", async (_case, message, drop) => {
    const c = conversation({ running: { turnId: "turn-9", clientMessageId: "prompt-9" },
      answers: { "agent_conversation.steer_turn": STEER_REFUSED } });
    const { input, tracking } = await trackedSend(c);
    drop(c, tracking, input);
    expect(await waiter(c, tracking)()).toMatchObject({ state: "failed", exitCode: 1,
      error: { code: "wait_message_dropped", message } });
  });

  it("does not call a message taken up when the turn it joined failed first", async () => {
    const c = conversation({ running: { turnId: "turn-9", clientMessageId: "prompt-9" } });
    const { tracking } = await trackedSend(c);
    expect(tracking.runningTurn).toEqual({ turnId: "turn-9", clientMessageId: "prompt-9" });
    append(c.f, turnEnded("prompt-9", "turn_failed"));
    c.f.timeline.activeTurn = null;
    expect(await waiter(c, tracking)()).toMatchObject({ state: "unknown", exitCode: 2, error: {
      code: "wait_message_turn_ended", message: "The turn it joined ended failed before Dure saw it taken up. " +
        "Read the conversation with dure transcript agent-chat to see whether the agent answered it before sending it again." } });
  });

  it("stops calling a held message held once the turn that held it failed", async () => {
    const c = conversation({ running: { turnId: "turn-9", clientMessageId: "prompt-9" } });
    const { input, tracking } = await trackedSend(c);
    append(c.f, promptState(input.receipt.inputId, "turn-9", "waiting"));
    const wait = waiter(c, tracking);
    expect(await wait()).toMatchObject({ observation: { state: "held" } });
    // The provider says nothing more of a prompt once its turn has ended.
    append(c.f, turnEnded("prompt-9", "turn_failed"));
    c.f.timeline.activeTurn = null;
    expect(await wait()).toMatchObject({ state: "unknown", error: { code: "wait_message_turn_ended" },
      observation: { state: "turn_ended", turnEnd: "turn_failed" } });
  });

  it("reads the whole timeline since the send in one look, a page at a time", async () => {
    const c = conversation({ running: { turnId: "turn-9", clientMessageId: "prompt-9" } });
    const { input, tracking } = await trackedSend(c);
    append(c.f, promptState(input.receipt.inputId, "turn-9", "waiting"));
    for (let row = 0; row < 2_200; row += 1) append(c.f, promptState("prompt-9", "turn-9", "started"));
    append(c.f, promptState(input.receipt.inputId, "turn-9", "started"));
    expect(await waiter(c, tracking)()).toMatchObject({ state: "completed" });
    const reads = c.f.requests.filter((request) => request.body.direction === "after");
    expect(reads.map((request) => request.body.cursor.sequence))
      .toEqual(Array.from({ length: 18 }, (_, page) => page * 128));
  });

  it("reads only rows it has not read on the next look", async () => {
    const c = conversation({ running: { turnId: "turn-9", clientMessageId: "prompt-9" } });
    const { input, tracking } = await trackedSend(c);
    append(c.f, promptState(input.receipt.inputId, "turn-9", "waiting"));
    const wait = waiter(c, tracking);
    await wait();
    await wait();
    const reads = c.f.requests.filter((request) => request.body.direction === "after");
    expect(reads.map((request) => request.body.cursor.sequence)).toEqual([0, 1]);
  });

  it("knows nothing of a message whose conversation was replaced", async () => {
    const c = conversation();
    const { tracking } = await trackedSend(c);
    c.f.timeline.rows = [];
    const answers = { "agent_conversation.read": { schemaVersion: 1, read: { type: "reset", binding: {}, reason: "epoch" } } };
    const replaced = sendBackend({ answers });
    for (const [id, input] of c.f.inputs) replaced.inputs.set(id, input);
    const wait = waiter({ ...c, f: replaced }, tracking);
    expect(await wait()).toMatchObject({ state: "unknown", error: { code: "wait_generation_changed" } });
  });

  it("fails for a receipt whose message the conversation never stored", async () => {
    const c = conversation();
    const { tracking } = await trackedSend(c);
    c.f.inputs.clear();
    expect(await waiter(c, tracking)()).toMatchObject({ state: "failed", exitCode: 1,
      error: { code: "wait_message_not_stored" } });
  });

  it("refuses --until acknowledged, which conversation input never reaches", async () => {
    const c = conversation();
    const { tracking } = await trackedSend(c);
    const sent = c.f.requests.length;
    expect(await waiter(c, tracking, ["--until", "acknowledged"])()).toMatchObject({ state: "unknown", exitCode: 2,
      error: { code: "wait_arguments_invalid" } });
    expect(c.f.requests).toHaveLength(sent);
  });

  it("refuses a receipt from another backend", async () => {
    const c = conversation();
    const { tracking } = await trackedSend(c);
    const observe = chatInputObserver({ ...tracking, backendId: "elsewhere" }, { requestBackend: c.f.requestBackend });
    await expect(observe({ backend: c.f.backend })).rejects.toThrow("Message receipt belongs to a different backend.");
  });
});
