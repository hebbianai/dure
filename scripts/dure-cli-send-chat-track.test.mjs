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
import { collectWait, parseWaitArguments } from "../cli/lib/wait-command.mjs";
import {
  appendTimelineRow, binding, promptState, runOf, sendBackend, turnEnded,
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
          receiptPath: expect.stringMatching(/message-receipts/) } });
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
      const send = () => command(["chatty", "hello", "--idempotency-key", "same-key", "--json"], { f });
      const first = await send();
      expect(first.send).not.toHaveBeenCalled();
      expect(JSON.parse(first.printed)).toMatchObject({ ok: false, error: { deliveryState: "not_sent",
        message: "The backend is busy. Nothing was sent. Run the same command again shortly.",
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
    });

  it("does not send a malformed key or reuse a receipt for different text", async () => {
    const f = sendBackend();
    const send = (text, key) => command(["chatty", text, "--idempotency-key", key, "--json"], { f });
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
    const send = () => command(["chatty", "hello", "--json", "--idempotency-key", "lost"], { f });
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

  it.each([["with --track", ["--track"]], ["without --track", []]])(
    "sends nothing, %s, to a list entry whose Chat profile lacks its conversation", async (_case, track) => {
      const { interactionSessionId: _missing, ...partial } = listedChat().interactionProfile;
      const c = await command(["chatty", ...track, "hello"],
        { registry: { agents: [{ ...listedChat(), interactionProfile: partial }] } });
      expect(c.failures).toEqual(["The structured interaction projection is invalid; refresh the selected agent. " +
        "Nothing was sent."]);
      nothingSent(c);
      expect(c.f.requests).toEqual([]);
    });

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
