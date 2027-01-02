import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";
import { BackendProfileError } from "../cli/lib/backend-profiles.mjs";
import { BackendTransportError } from "../cli/lib/backend-transport.mjs";
import { chatInputObserver } from "../cli/lib/chat-input-tracking.mjs";
import { parseOpts } from "../cli/lib/cli-options.mjs";
import { matchingAgents } from "../cli/lib/client-registry.mjs";
import { runSendCommand } from "../cli/lib/send-command.mjs";
import { readMessageTracking } from "../cli/lib/tracked-message.mjs";
import { collectWait, parseWaitArguments, runWaitCommand } from "../cli/lib/wait-command.mjs";
import {
  SLEEP, appendTimelineRow, binding, promptState, runOf, runtimeOf, sendBackend, turnEnded,
} from "./fixtures/send-backend.mjs";

// `dure send --track` to a Chat agent, whether the app's Agent list carries
// it or only its backend names it: the same tracked conversation input,
// refusals and `dure wait --message` outcomes either way (#1890).

const homes = [];
afterEach(() => {
  vi.restoreAllMocks();
  for (const home of homes.splice(0)) fs.rmSync(home, { recursive: true, force: true });
});

/** `chatty` (agent-chat) as the app's Agent list carries a Chat agent. */
const listedChat = (interactionSessionId = binding.interactionSessionId) => ({
  id: "agent-chat", name: "chatty", displayName: "chatty", project: "fixture", sessionId: "chat-session-1",
  kind: "local", provider: "claude",
  interactionProfile: { schemaVersion: 1, kind: "structured_protocol", backendProfileId: "local", interactionSessionId },
});

/** The same Chat agent, listed by the app or found by its backend's Run
 * record, with a Session each way names it by. */
const TARGETS = {
  listed: { registry: () => ({ agents: [listedChat()] }), runs: [], session: "chat-session-1" },
  found: { registry: () => ({ agents: [] }), runs: [runOf({ agentId: "agent-chat", name: "chatty" })],
    session: "claude-chat-relay" },
};
const EACH_TARGET = [["the app lists", "listed"], ["its backend names", "found"]];

/** runSendCommand as dure.mjs wires it, against `f` (sendBackend), in a
 * DURE_HOME of its own. `send` stands for the app's own chat route. */
async function command(args, {
  target = "listed", registry = TARGETS[target].registry(), f = sendBackend({ runs: TARGETS[target].runs }),
  backend = f.backend, delivery = null,
} = {}) {
  const home = fs.mkdtempSync(path.join(os.tmpdir(), "dure-send-chat-track-"));
  homes.push(home);
  const stdout = vi.spyOn(process.stdout, "write").mockClear().mockImplementation(() => true);
  vi.spyOn(process.stderr, "write").mockImplementation(() => true);
  const failures = [];
  const c = {
    parseOptions: parseOpts, loadRegistry: () => registry,
    resolveAgent: (reg, query) => matchingAgents(reg, query)[0] ?? query,
    send: vi.fn(async () => ({ agentId: "agent-chat", sessionId: binding.interactionSessionId, enter: true,
      receipt: { kind: "structured_chat", delivery: "sent" } })),
    sendExactSession: vi.fn(), sendTracked: vi.fn(),
    sendDelivery: vi.fn(async () => delivery),
    targetBackend: vi.fn(async () => backend), requestBackend: f.requestBackend,
    fail: (message) => failures.push(message), environment: { DURE_HOME: home },
  };
  await runSendCommand(args, c);
  const receipts = path.join(home, "message-receipts");
  return { ...c, failures, f, printed: stdout.mock.calls.join(""),
    trackingFiles: () => (fs.existsSync(receipts) ? fs.readdirSync(receipts) : []) };
}

function nothingSent(c) {
  expect(c.f.writes()).toEqual([]);
  expect(c.trackingFiles()).toEqual([]);
  expect(c.send).not.toHaveBeenCalled();
  expect(c.sendTracked).not.toHaveBeenCalled();
  expect(c.sendExactSession).not.toHaveBeenCalled();
}

/** `dure wait --message <receiptPath> --timeout 0` on `f`, read once. */
function waitOnce(f, receiptPath) {
  const tracking = readMessageTracking(receiptPath);
  const options = parseWaitArguments(["--message", receiptPath, "--timeout", "0"]);
  return collectWait(options, { backend: f.backend, tracking,
    queryMessage: chatInputObserver(tracking, { requestBackend: f.requestBackend }) });
}

describe("what a Chat input waits for", () => {
  const inspect = "agent_conversation.inspect_input";
  const capability = "agent_conversation.inspect_input.wait.v1";
  function waiting(wait, options = {}) {
    const f = sendBackend({ delivers: true, queues: wait.kind === "not_taken_up" ? undefined : "",
      capabilities: [capability], ...options, answers: {
        [inspect]: ({ body, requiredCapabilities }) => {
          const input = f.inputs.get(body.clientMessageId);
          return { input, ...(input && requiredCapabilities.includes(capability) ? { wait } : {}) };
        },
      } });
    return f;
  }

  async function read(f, receiptPath, ...flags) {
    const tracking = readMessageTracking(receiptPath);
    let printed;
    const code = await runWaitCommand(["--message", receiptPath, "--timeout", "0", ...flags], {
      resolveContext: async () => ({ backend: f.backend,
        queryMessage: chatInputObserver(tracking, { requestBackend: f.requestBackend }) }),
      output: (text) => { printed = text; },
    });
    expect(code).toBe(124);
    return printed;
  }

  it.each([
    [{ kind: "turn" }, "Waits for the current turn to finish."],
    [{ kind: "question" }, "Waits for the answer to a question in the conversation."],
    [{ kind: "permission" }, "Waits for someone to approve or deny a permission request."],
    [{ kind: "earlier", count: 1 }, "Waits for 1 earlier input to leave the queue."],
    [{ kind: "earlier", count: 2 }, "Waits for 2 earlier inputs to leave the queue."],
    [{ kind: "not_taken_up" }, "The provider has the message. It hasn't started it yet."],
  ])("says what ends $kind in both commands and keeps only the typed wait", async (wait, words) => {
    const f = waiting({ ...wait, text: "private" });
    const held = wait.kind === "not_taken_up";
    const { printed } = await command(["chatty", "--track", "--json", "hello"], { f });
    const { receipt, diagnostic } = JSON.parse(printed);
    expect(receipt.wait).toEqual(wait);
    expect(diagnostic.message).toBe(`${words} Don't send it again.`);
    expect(printed).not.toContain("private");
    const json = await read(f, receipt.receiptPath, "--json");
    expect(JSON.parse(json)).toMatchObject({ observation: { wait, state: held ? "held" : "queued" },
      diagnostic: { message: words } });
    expect(json).not.toContain("private");
    expect(await read(f, receipt.receiptPath)).toContain(`\n${words}\n`);
    expect(f.writes()).toHaveLength(1);
    expect((await command(["chatty", "hello"], { f })).printed).toContain(`\n${words} Don't send it again.\n`);
  });

  it.each([[[], "turn"], [[capability], "future"], [[capability], "earlier"]])(
    "keeps the generic receipt for an older backend or an unknown wait (%j, %s)", async (capabilities, kind) => {
      const f = waiting({ kind, text: "private" }, { capabilities });
      const { printed } = await command(["chatty", "--track", "--json", "hello"], { f });
      expect(f.operations().includes(inspect)).toBe(capabilities.length > 0);
      const { receipt } = JSON.parse(printed);
      expect(receipt).not.toHaveProperty("wait");
      const report = JSON.parse(await read(f, receipt.receiptPath, "--json"));
      expect(report.observation).not.toHaveProperty("wait");
      expect(report.diagnostic.message).toBe("Queued in agent-chat's conversation until a turn can take it.");
    });

  it("keeps a Resume ahead of the queue's reason", async () => {
    const f = waiting({ kind: "earlier", count: 1 }, { providerGone: true });
    appendTimelineRow(f, { body: { type: "lifecycle", state: "session_exited",
      detail: JSON.stringify({ reason: "managed_provider_launch_failed: codex: thread/resume refused" }) } });
    const { printed } = await command(["chatty", "--track", "--json", "hello"], { f });
    const { diagnostic, receipt } = JSON.parse(printed);
    expect(diagnostic.reason).toBe("restart_failed");
    expect(receipt).not.toHaveProperty("wait");
    const report = await waitOnce(f, receipt.receiptPath);
    expect(report.error.message).toContain("Resume it with");
    expect(report.observation).not.toHaveProperty("wait");
  });
});

describe("dure send to a Chat agent the app lists", () => {
  it.each([["its name", "chatty"], ["project/name", "fixture/chatty"], ["its Agent ID", "agent-chat"],
    ["its Session", "chat-session-1"]])(
    "sends conversation input named by %s through its backend, and dure wait --message follows it until a turn takes it up",
    async (_case, name) => {
      const c = await command([name, "--track", "--json", "hello"]);
      expect(c.failures).toEqual([]);
      expect(c.send).not.toHaveBeenCalled();
      expect(c.sendTracked).not.toHaveBeenCalled();
      expect(c.sendDelivery).toHaveBeenCalledWith(expect.objectContaining({ id: "agent-chat", chat: true }), c.f.backend);
      expect(c.targetBackend).toHaveBeenCalledWith(expect.objectContaining({ id: "agent-chat",
        interactionProfile: expect.objectContaining({ backendProfileId: "local" }) }));
      const [start] = c.f.writes();
      expect(start).toMatchObject({ operation: "agent_conversation.start_turn",
        body: { interactionSessionId: "claude-chat-conversation", input: "[dure send · unregistered] hello" } });
      const report = JSON.parse(c.printed);
      expect(report).toEqual({ apiVersion: "dure.send/v1", ok: true,
        target: { agentId: "agent-chat", sessionId: "claude-chat-conversation" },
        receipt: { kind: "structured_chat", delivery: "sent", inputId: start.body.clientMessageId,
          receiptPath: expect.stringMatching(/message-receipts/) },
        timeline: { stage: "woke", queuedAtMs: expect.any(Number),
          wake: { state: "triggered", atMs: expect.any(Number), reasonCode: null },
          wokeAtMs: expect.any(Number), readAtMs: null, acknowledgedAtMs: null } });
      expect(readMessageTracking(report.receipt.receiptPath)).toMatchObject({
        apiVersion: "dure.chat-input-tracking/v1", backendId: "local", agentId: "agent-chat",
        interactionSessionId: "claude-chat-conversation", messageIds: { direct: start.body.clientMessageId } });
      expect(await waitOnce(c.f, report.receipt.receiptPath)).toMatchObject({ state: "unknown", exitCode: 124,
        observation: { state: "reached" } });
      appendTimelineRow(c.f, turnEnded(start.body.clientMessageId, "turn_completed"));
      c.f.timeline.activeTurn = null;
      expect(await waitOnce(c.f, report.receipt.receiptPath)).toMatchObject({ state: "completed", exitCode: 0,
        observation: { kind: "chat_input", state: "taken_up" } });
    });

  it("names the Agent as the app's list does, and the tracking file to wait on", async () => {
    const c = await command(["chatty", "--track", "hello"]);
    expect(c.printed).toMatch(/ fixture\/chatty chat · sent\nTrack: dure wait --message ".*message-receipts.*\.json" --json\n$/);
  });

  it.each([["--no-enter"], ["--no-enter", "--window-label", "main"]])("keeps draft input %s in the app", async (...flags) => {
    const c = await command(["chatty", ...flags, "hello"]);
    expect(c.failures).toEqual([]);
    expect(c.send).toHaveBeenCalledTimes(1);
    expect(c.f.requests).toEqual([]);
  });

  it.each(["agent_conversation.read", "agent_conversation.start_turn"])(
    "retries the same key once the backend admits %s, without needing a Chat page", async (operation) => {
      const answers = { [operation]: new BackendTransportError("backend_transport_remote_error", {
        details: { code: "backend_busy", disposition: "retry_same" },
      }) };
      const f = sendBackend({ answers });
      const send = () => command(["chatty", "--idempotency-key", "same-key", "--json", "hello"], { f });
      const first = await send();
      expect(first.send).not.toHaveBeenCalled();
      expect(JSON.parse(first.printed)).toMatchObject({ ok: false, error: { deliveryState: "not_sent",
        message: "The backend is busy or starting. Nothing was sent. Sending again won't deliver it twice.",
        cause: { remoteCode: "backend_busy", disposition: "retry_same" } } });
      expect(f.inputs.size).toBe(0);

      delete answers[operation];
      const retry = await send();
      expect(retry.failures).toEqual([]);
      expect(JSON.parse(retry.printed)).toMatchObject({ ok: true, receipt: { delivery: "sent" } });
      const writes = f.writes().length;
      expect((await send()).printed).toBe(retry.printed);
      expect(f.writes()).toHaveLength(writes);
      expect(f.inputs.size).toBe(1);
      expect(retry.trackingFiles()).toEqual([]);
    }, 15_000);

  it("does not send a malformed key or reuse a receipt for different text", async () => {
    const f = sendBackend();
    const send = (text, key) => command(["chatty", "--idempotency-key", key, "--json", text], { f });
    expect(JSON.parse((await send("hello", "bad key")).printed).error.code).toBe("dure_send_invalid_arguments");
    expect(f.requests).toEqual([]);
    expect((await send("hello", "key")).failures).toEqual([]);
    expect(JSON.parse((await send("other", "key")).printed).error.code).toBe("idempotency_conflict");
    expect(f.writes()).toHaveLength(1);
  });

  it("checks the original receipt after a lost answer without writing twice", async () => {
    const f = sendBackend();
    const request = f.requestBackend;
    f.requestBackend = async (...args) => {
      const response = await request(...args);
      if (args[1].operation.endsWith(".start_turn")) throw new BackendTransportError("backend_transport_timeout");
      return response;
    };
    const send = () => command(["chatty", "--json", "--idempotency-key", "lost", "hello"], { f });
    expect(JSON.parse((await send()).printed).error.deliveryState).toBe("outcome_unknown");
    expect(JSON.parse((await send()).printed).receipt.delivery).toBe("sent");
    expect(f.writes()).toHaveLength(1);
  });

  it.each([["untracked", []], ["tracked", ["--track"]]])("refuses %s input when the conversation changed", async (_, flags) => {
    const c = await command(["chatty", ...flags, "hello"], { registry: { agents: [listedChat("older-conversation")] } });
    expect(c.failures).toEqual(["The conversation of agent-chat on its backend is not the one the app's Agent list " +
      "shows. Nothing was sent; send again once the app lists its current one."]);
    nothingSent(c);
  });

  it("reads no runtime for a whole list entry before it sends", async () => {
    const c = await command(["chatty", "hello"]);
    expect(c.failures).toEqual([]);
    expect(c.f.operations()).not.toContain(INSPECT);
    expect(c.f.writes()).toHaveLength(1);
  });

  it.each([["with --track", ["--track"]], ["without --track", []]])(
    "keeps a draft to a list entry whose Chat profile is not whole in the app, which refuses it, %s",
    async (_case, track) => {
      const c = await command(["chatty", ...track, "--no-enter", "hello"], { registry: incomplete("backendProfileId") });
      expect(c.failures).toHaveLength(1);
      nothingSent(c);
      expect(c.f.requests).toEqual([]);
    });
});

const INSPECT = "agent_runtime.projection.inspect";
const WAKE = "agent_runtime.wake";

/** The app's list with `chatty` (agent-chat) whose Chat profile lacks `field`. */
function incomplete(field) {
  const { [field]: _missing, ...partial } = listedChat().interactionProfile;
  return { agents: [{ ...listedChat(), interactionProfile: partial }] };
}

/** The operations of `c` against its backend, by kind: runtime reads, wakes
 * and conversation writes. */
const counts = (c) => ({ inspect: c.f.operations().filter((op) => op === INSPECT).length,
  wake: c.f.operations().filter((op) => op === WAKE).length, write: c.f.writes().length });

describe("dure send to a Chat agent whose list entry is not whole", () => {
  describe.each([["untracked", []], ["tracked", ["--track"]]])("%s", (_case, track) => {
    it.each([["its conversation", "interactionSessionId"], ["its backend", "backendProfileId"]])(
      "reads the runtime once by its Agent ID when the entry lacks %s, and sends once through its conversation",
      async (_missing, field) => {
        const c = await command(["chatty", ...track, "--json", "hello"], { registry: incomplete(field) });
        expect(c.failures).toEqual([]);
        expect(counts(c)).toEqual({ inspect: 1, wake: 0, write: 1 });
        expect(c.f.requests.find((request) => request.operation === INSPECT).body).toEqual({ schemaVersion: 1,
          agentId: "agent-chat" });
        // Only the backend the list places the entry on is asked, once; no name is resolved again.
        expect(c.targetBackend.mock.calls.every(([entry]) => entry.id === "agent-chat")).toBe(true);
        expect(c.f.operations()).not.toContain("agent_spawn.list");
        const report = JSON.parse(c.printed);
        expect(report).toMatchObject({ ok: true, target: { agentId: "agent-chat", sessionId: binding.interactionSessionId },
          receipt: { kind: "structured_chat", delivery: "sent" } });
        expect(Boolean(report.receipt.receiptPath)).toBe(track.length > 0);
        expect(c.send).not.toHaveBeenCalled();
      });

    it("wakes it once when its backend has it dormant, then sends once", async () => {
      const f = sendBackend({ agents: { "agent-chat": { interactionProfile: "structured_protocol", state: "dormant" } } });
      const c = await command(["chatty", ...track, "--json", "hello"], { registry: incomplete("backendProfileId"), f });
      expect(c.failures).toEqual([]);
      expect(counts(c)).toEqual({ inspect: 1, wake: 1, write: 1 });
      expect(c.f.requests.find((request) => request.operation === WAKE).body).toMatchObject({ agentId: "agent-chat",
        operationId: SLEEP.operationId, expectedJournalRevision: SLEEP.journalRevision });
      expect(JSON.parse(c.printed).receipt).toMatchObject({ delivery: "sent", woke: true });
    });

    it("keeps the conversation the entry names as a fence", async () => {
      const { backendProfileId: _missing, ...partial } = listedChat("older-conversation").interactionProfile;
      const c = await command(["chatty", ...track, "hello"],
        { registry: { agents: [{ ...listedChat(), interactionProfile: partial }] } });
      expect(c.failures).toEqual(["The conversation of agent-chat on its backend is not the one the app's Agent list " +
        "shows. Nothing was sent; send again once the app lists its current one."]);
      expect(counts(c)).toEqual({ inspect: 1, wake: 0, write: 0 });
      nothingSent(c);
    });

    const projection = "The structured interaction projection is invalid; refresh the selected agent.";
    const inTerminal = `${projection} Backend local runs fixture/chatty in a terminal, not a chat. Nothing was sent.`;
    it.each([
      ["runs no such Agent", undefined, `${projection} Backend local runs fixture/chatty in no chat (unmanaged). ` +
        "Nothing was sent. Find a live Agent with: dure ls --alive"],
      ["has closed it", { state: "closed" }, `${projection} Backend local runs fixture/chatty in no chat ` +
        "(closed:stopped). Nothing was sent. Find a live Agent with: dure ls --alive"],
      ["runs it in a terminal, not the chat the list names",
        { interactionProfile: "native_cli", sessionId: "session-chat", workspaceId: "workspace-chat" }, inTerminal],
      // Waking it would start a terminal, which this send could not use.
      ["has it dormant in a terminal", { interactionProfile: "native_cli", state: "dormant" }, inTerminal],
    ])("sends nothing when its backend %s, and says so", async (_case, agent, message) => {
      const f = sendBackend({ agents: { "agent-chat": agent } });
      const c = await command(["chatty", ...track, "--json", "hello"], { registry: incomplete("interactionSessionId"), f });
      expect(c.failures).toEqual([message]);
      expect(JSON.parse(c.printed).error).toEqual({ code: "dure_send_target_unavailable", message,
        deliveryState: "not_sent" });
      expect(counts(c)).toEqual({ inspect: 1, wake: 0, write: 0 });
      nothingSent(c);
    });

    it("asks only the backend the list places it on, not another that runs the same Agent ID", async () => {
      // `local` runs agent-chat in a chat; the entry places it on `server`, which does not.
      const elsewhere = sendBackend();
      const placed = sendBackend({ agents: { "agent-chat": undefined } });
      placed.backend.profile.id = "server";
      const route = (profile, request) =>
        (profile.id === "server" ? placed : elsewhere).requestBackend(profile, request);
      const { interactionSessionId: _missing, ...partial } = { ...listedChat().interactionProfile,
        backendProfileId: "server" };
      const c = await command(["chatty", ...track, "hello"], { f: { ...placed, requestBackend: route },
        backend: placed.backend, registry: { agents: [{ ...listedChat(), interactionProfile: partial }] } });
      expect(c.failures).toEqual([`${projection} Backend server runs fixture/chatty in no chat (unmanaged). ` +
        "Nothing was sent. Find a live Agent with: dure ls --alive"]);
      expect(counts(c)).toEqual({ inspect: 1, wake: 0, write: 0 });
      expect(elsewhere.requests).toEqual([]);
      expect(c.targetBackend.mock.calls.map(([entry]) => entry.interactionProfile.backendProfileId)).toEqual(["server"]);
    });

    it("writes once and asks for a receipt lookup, never a fresh send, when the message's answer is lost", async () => {
      const f = sendBackend();
      const request = f.requestBackend;
      f.requestBackend = async (...args) => {
        const response = await request(...args);
        if (args[1].operation.endsWith(".start_turn")) throw new BackendTransportError("backend_transport_timeout");
        return response;
      };
      const c = await command(["chatty", ...track, "--json", "hello"], { registry: incomplete("backendProfileId"), f });
      const { error } = JSON.parse(c.printed);
      expect(error).toMatchObject({ code: "chat_input_uncertain", deliveryState: "outcome_unknown" });
      expect(error.message).toContain(track.length ? "and do not resend." : "before sending again with --idempotency-key");
      expect(Boolean(error.receiptPath)).toBe(track.length > 0);
      expect(counts(c)).toEqual({ inspect: 1, wake: 0, write: 1 });
    });

    it.each([
      ["is offline", new BackendTransportError("backend_transport_unavailable")],
      ["answers for another Agent", runtimeOf("agent-other", { interactionProfile: "structured_protocol" })],
    ])("sends nothing, and says its backend could not be read, when the backend %s", async (_case, answer) => {
      const f = sendBackend({ answers: { [INSPECT]: answer } });
      const c = await command(["chatty", ...track, "--json", "hello"], { registry: incomplete("interactionSessionId"), f });
      const { error } = JSON.parse(c.printed);
      expect(error).toMatchObject({ code: "dure_send_target_unreadable", deliveryState: "not_sent" });
      expect(error.message).toMatch(/^Could not ask the backend what fixture\/chatty is \([a-z_]+\)\. Nothing was sent\.$/);
      expect(counts(c)).toEqual({ inspect: 1, wake: 0, write: 0 });
      nothingSent(c);
    });
  });
});

describe("dure send to a Chat agent the app lists, against a backend", () => {
  it.each([
    ["whose profile this computer does not have", { backend: { error: new BackendProfileError(
      "backend_profiles_selection_not_found", "selected backend profile does not exist") } },
    "The backend cannot be used (backend_profiles_selection_not_found): selected backend profile does not exist. " +
      "Nothing was sent."],
    ["that does not answer", { f: sendBackend({ answers: {
      "agent_conversation.inspect": new BackendTransportError("backend_transport_unavailable") } }) },
    "Could not read the conversation of agent-chat (backend_transport_unavailable). Nothing was sent."],
  ])("sends nothing and keeps no tracking file for a backend %s", async (_case, setup, refusal) => {
    const c = await command(["chatty", "--track", "hello"], setup);
    expect(c.failures).toEqual([refusal]);
    nothingSent(c);
  });
});

describe.each(EACH_TARGET)("dure send to a Chat agent %s", (_case, target) => {
  it.each([["without --track", []], ["with --track", ["--track"]]])("refuses --replaces %s", async (_track, track) => {
    const c = await command(["chatty", ...track, "--replaces", "status", "hello"], { target });
    expect(c.failures).toEqual(["chatty is a Chat agent: dure send reaches it through its conversation, which " +
      "has no inbox for --replaces. Send without --replaces; dure transcript agent-chat shows the conversation. " +
      "Nothing was sent."]);
    nothingSent(c);
  });

  it.each([["without --track", []], ["with --track", ["--track"]]])(
    "refuses a Run's inbox delivery, which it has no inbox for, %s", async (_track, track) => {
      const c = await command(["chatty", ...track, "hello"], { target, delivery: "inbox" });
      expect(c.failures).toEqual(["chatty takes dure send only through its durable inbox, as chosen when its Run " +
        "started, and it runs as a Chat agent now, which has no inbox. Nothing was sent."]);
      nothingSent(c);
    });

  it.each([
    ["its turn completed", "turn_completed", { state: "completed", exitCode: 0, observation: { state: "taken_up" } }],
    ["its turn failed first", "turn_failed", { state: "unknown", exitCode: 2, error: { code: "wait_message_turn_ended" } }],
    ["its provider dropped it", "canceled", { state: "failed", exitCode: 1, error: { code: "wait_message_dropped" } }],
  ])("dure wait --message reports a tracked message once %s", async (_outcome, end, expected) => {
    const c = await command(["chatty", "--track", "--json", "hello"], { target });
    const { clientMessageId, turnId } = c.f.writes()[0].body;
    appendTimelineRow(c.f, end === "canceled" ? promptState(clientMessageId, turnId, end)
      : turnEnded(clientMessageId, end));
    c.f.timeline.activeTurn = null;
    expect(await waitOnce(c.f, JSON.parse(c.printed).receipt.receiptPath)).toMatchObject(expected);
  });
});
