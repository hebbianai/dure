import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";
import { deferredWake } from "../cli/lib/deferred-wake.mjs";
import {
  chatMessageTimeline,
  classifyWake,
  formatDeliveryTimeline,
  sendTimeline,
  toClientTimeline,
  trackedMessageTimeline,
} from "../cli/lib/delivery-timeline.mjs";
import { formatDelivery } from "../cli/lib/send-command.mjs";
import { readAgentManagerLinks, readAgentNames } from "../cli/lib/listed-agent-names.mjs";
import { MESSAGE_TRACKING, writeMessageTracking } from "../cli/lib/tracked-message.mjs";
import { parseUnreadLimit, parseWaitForRoom } from "../cli/lib/wait-duration.mjs";
import { collectWait, parseWaitArguments, runWaitCommand } from "../cli/lib/wait-command.mjs";

const roots = [];
afterEach(() => {
  for (const root of roots.splice(0)) fs.rmSync(root, { recursive: true, force: true });
});

const backend = { profile: { id: "local", expected: { capabilities: [] } }, transportOptions: {} };

describe("shared wait duration parsing", () => {
  it("parses valid unread limits up to 24h and rejects invalid values", () => {
    expect(parseUnreadLimit("30s")).toEqual({ ms: 30_000, label: "30s" });
    expect(parseUnreadLimit("15m")).toEqual({ ms: 900_000, label: "15m" });
    expect(parseUnreadLimit("24h")).toEqual({ ms: 86_400_000, label: "24h" });
    for (const bad of ["0s", "0m", "25h", "1441m", "-5m", "15", "soon", ""]) {
      expect(() => parseUnreadLimit(bad), bad).toThrow(/--unread-limit takes a duration/);
    }
    expect(parseWaitForRoom("2h")).toEqual({ ms: 7_200_000, label: "2h" });
    expect(() => parseWaitForRoom("3h")).toThrow(/--wait-for-room takes a duration/);
  });
});

describe("wake classification and uncertain/pending diagnostics", () => {
  it("surfaces uncertain, pending, and missing wakes instead of returning null", () => {
    const uncertain = [{ receiptId: "d1", state: "queued", wake: { state: "uncertain", updatedAtMs: 1_000 } }];
    expect(classifyWake(uncertain)).toEqual({ state: "uncertain", atMs: 1_000, reasonCode: null });
    expect(deferredWake(uncertain)).toMatchObject({
      reason: "wake_uncertain",
      wakeReasonCode: null,
      message: expect.stringContaining("outcome is uncertain"),
    });

    const pending = [{ receiptId: "d2", state: "queued", wake: { state: "pending", updatedAtMs: 2_000 } }];
    expect(classifyWake(pending)).toEqual({ state: "pending", atMs: 2_000, reasonCode: null });
    expect(deferredWake(pending)).toMatchObject({
      reason: "wake_pending",
      wakeReasonCode: null,
      message: expect.stringContaining("has not settled yet"),
    });

    const missingWake = [{ receiptId: "d3", state: "queued" }];
    expect(classifyWake(missingWake)).toEqual({ state: "pending", atMs: null, reasonCode: null });
    expect(deferredWake(missingWake)).toMatchObject({ reason: "wake_pending" });

    // Once observed, an earlier non-triggered wake no longer raises a diagnostic.
    const readAlready = [{
      delivery: { receiptId: "d4", state: "observed", wake: { state: "uncertain", updatedAtMs: 1_000 } },
      observedAtMs: 5_000,
    }];
    expect(deferredWake(readAlready)).toBeNull();
  });

  it("includes explicit timeline in dure send JSON and text for durable, chat, resting, and untracked sends", () => {
    const agent = { id: "agent-1", name: "worker" };
    const triggered = {
      sessionId: "s1", workspaceId: "w1", acceptedAtMs: 1_000,
      receipt: {
        kind: "durable_message", interactionId: "message.1", receiptPath: "/private/m1.json", delivery: "accepted",
        deliveries: [{ receiptId: "d1", state: "queued", wake: { state: "triggered", updatedAtMs: 1_200 } }],
      },
    };
    const triggeredJson = JSON.parse(formatDelivery(agent, triggered, { json: true }));
    expect(triggeredJson.timeline).toEqual({
      stage: "woke", queuedAtMs: 1_000,
      wake: { state: "triggered", atMs: 1_200, reasonCode: null },
      wokeAtMs: 1_200, readAtMs: null, acknowledgedAtMs: null,
    });
    expect(triggeredJson).not.toHaveProperty("diagnostic");
    const triggeredText = formatDelivery(agent, triggered, { json: false });
    expect(triggeredText).toContain("Message accepted.\n");
    expect(triggeredText).toContain("Timeline: queued ");
    expect(triggeredText).toContain("woke ");

    const uncertain = {
      sessionId: "s1", workspaceId: "w1", acceptedAtMs: 1_000,
      receipt: {
        kind: "durable_message", interactionId: "message.2", receiptPath: "/private/m2.json", delivery: "accepted",
        deliveries: [{ receiptId: "d2", state: "queued", wake: { state: "uncertain", updatedAtMs: 1_100 } }],
      },
    };
    const uncertainJson = JSON.parse(formatDelivery(agent, uncertain, { json: true }));
    expect(uncertainJson.diagnostic).toMatchObject({ reason: "wake_uncertain" });
    expect(uncertainJson.timeline).toMatchObject({ stage: "queued", wake: { state: "uncertain", atMs: 1_100 } });
    expect(formatDelivery(agent, uncertain, { json: false })).toContain("outcome is uncertain");

    const untrackedJson = JSON.parse(formatDelivery(agent, { sessionId: "s1", workspaceId: "w1", receipt: { atomic: true } }, { json: true }));
    expect(untrackedJson.timeline).toEqual({
      stage: "untracked", queuedAtMs: null,
      wake: { state: "untracked", atMs: null, reasonCode: null },
      wokeAtMs: null, readAtMs: null, acknowledgedAtMs: null,
    });

    expect(sendTimeline({ receipt: { kind: "structured_chat", delivery: "queued" }, providerGone: true })).toMatchObject({
      stage: "queued", wake: { state: "queued", reasonCode: "provider_not_running" },
    });
    expect(sendTimeline({ receipt: { kind: "resting_agent", delivery: "sent" }, firstPrompt: { state: "held" } })).toMatchObject({
      stage: "queued", wake: { state: "queued", reasonCode: "first_prompt_held" },
    });
  });
});

describe("per-message delivery timeline and unread-limit alerts", () => {
  it("projects queued -> woke -> read -> acknowledged timelines for terminal, chat, and remote outbox messages", () => {
    const t0 = 1_700_000_000_000;
    const readTerminal = trackedMessageTimeline({
      acceptedAtMs: t0,
      observed: true,
      acknowledged: false,
      deliveries: [{
        queuedAtMs: t0,
        observedAtMs: t0 + 90_000,
        acknowledgedAtMs: null,
        delivery: { receiptId: "d1", state: "observed", wake: { state: "triggered", updatedAtMs: t0 + 2_000 } },
      }],
    }, { nowMs: t0 + 180_000, unreadLimitMs: 60_000 });
    expect(readTerminal).toEqual({
      stage: "read", queuedAtMs: t0,
      wake: { state: "triggered", atMs: t0 + 2_000, reasonCode: null },
      wokeAtMs: t0 + 2_000, readAtMs: t0 + 90_000, acknowledgedAtMs: null,
      unreadLimitMs: 60_000, overdue: false,
    });
    expect(formatDeliveryTimeline(readTerminal, { nowMs: t0 + 180_000 })).toBe("queued 3m ago · woke 2m ago · read 1m ago");

    const chatRead = chatMessageTimeline(
      { state: "taken_up", queuedAtMs: t0, wokeAtMs: t0 + 1_000, readAtMs: t0 + 5_000 },
      { sentAtMs: t0 },
      { nowMs: t0 + 60_000, unreadLimitMs: 30_000 },
    );
    expect(chatRead).toMatchObject({ stage: "read", queuedAtMs: t0, wokeAtMs: t0 + 1_000, readAtMs: t0 + 5_000, overdue: false });

    const outboxDelivered = toClientTimeline({ state: "delivered", createdAtMs: t0, settledAtMs: t0 + 30_000 }, { nowMs: t0 + 120_000 });
    expect(outboxDelivered).toEqual({
      stage: "delivered", queuedAtMs: t0, deliveredAtMs: t0 + 30_000,
      wake: { state: "unavailable", atMs: null, reasonCode: "remote_outbox_boundary" },
      wokeAtMs: null, readAtMs: null, acknowledgedAtMs: null,
    });
    expect(formatDeliveryTimeline(outboxDelivered, { nowMs: t0 + 120_000 })).toContain("delivered to computer");
    expect(formatDeliveryTimeline(outboxDelivered, { nowMs: t0 + 120_000 })).toContain("read not disclosed across host");

    // Waiting outbox entries report outbox age, whereas expired/unsupported/not_delivered map cleanly without unreadMs.
    expect(toClientTimeline({ state: "waiting", createdAtMs: t0 }, { nowMs: t0 + 120_000 })).toMatchObject({
      stage: "queued", unreadMs: 120_000,
    });
    for (const settledState of ["not_delivered", "expired", "unsupported"]) {
      const settled = toClientTimeline({ state: settledState, createdAtMs: t0, settledAtMs: t0 + 10_000 }, { nowMs: t0 + 120_000 });
      expect(settled.stage, settledState).toBe("not_delivered");
      expect(settled, settledState).not.toHaveProperty("unreadMs");
    }

    // Already-observed terminal receipts without observedAtMs never mark overdue or emit unreadMs.
    const observedNoTimestamp = trackedMessageTimeline(
      { acceptedAtMs: t0, observed: true, acknowledged: false, deliveries: [] },
      { nowMs: t0 + 3_600_000, unreadLimitMs: 60_000 },
    );
    expect(observedNoTimestamp).toMatchObject({ stage: "read", readAtMs: null, overdue: false, unreadLimitMs: 60_000 });
    expect(observedNoTimestamp).not.toHaveProperty("unreadMs");

    // Re-projecting a held Chat observation preserves wake.atMs across passes.
    const firstHeld = chatMessageTimeline(
      { state: "held", queuedAtMs: t0, wokeAtMs: t0 + 5_000, wait: { kind: "not_taken_up" } },
      { sentAtMs: t0 },
      { nowMs: t0 + 10_000 },
    );
    const secondHeld = chatMessageTimeline(
      { state: "held", timeline: firstHeld, wait: { kind: "not_taken_up" } },
      { sentAtMs: t0 },
      { nowMs: t0 + 20_000 },
    );
    expect(secondHeld.wake).toEqual({ state: "held", atMs: t0 + 5_000, reasonCode: "not_taken_up" });

    // MCP deferredWake options suppress missing-wake noise and omit CLI-only track commands.
    expect(deferredWake([{ endpoint: { sessionIdentity: { sessionId: "s1" } } }], { trackHint: false, includeMissingWake: false })).toBeNull();
    const mcpUncertain = deferredWake([{ wake: { state: "uncertain" } }], { trackHint: false, includeMissingWake: false });
    expect(mcpUncertain).toMatchObject({ reason: "wake_uncertain" });
    expect(mcpUncertain.message).not.toContain("dure wait --message");
  });

  it("alerts immediately on dure wait --message --unread-limit when a terminal message is already overdue", async () => {
    const t0 = 1_700_000_000_000;
    const nowMs = t0 + 20 * 60_000;
    const options = parseWaitArguments(["--message", "/private/receipt.json", "--timeout", "0", "--unread-limit", "15m"]);
    expect(options.unreadLimit).toEqual({ ms: 15 * 60_000, label: "15m" });
    const report = await collectWait(options, {
      backend,
      tracking: { name: "worker", query: { interactionId: "message.1" } },
      wallNow: () => nowMs,
      queryMessage: async () => ({
        receipt: {
          interactionId: "message.1",
          acceptedAtMs: t0,
          observed: false,
          acknowledged: false,
          wakeTurnStarted: false,
          deliveries: [{
            queuedAtMs: t0,
            observedAtMs: null,
            acknowledgedAtMs: null,
            delivery: { receiptId: "d1", state: "queued", wake: { state: "queued_until_next_turn", reasonCode: "hmux_input_draft_pending", updatedAtMs: t0 + 1_000 } },
          }],
        },
      }),
    });
    expect(report).toMatchObject({
      state: "failed",
      exitCode: 1,
      target: { interactionId: "message.1", until: "observed", unreadLimitMs: 15 * 60_000 },
      error: {
        code: "wait_message_unread_overdue",
        message: expect.stringContaining("to worker has stayed unread for 20m, past the 15m limit"),
      },
      diagnostic: { reason: "wake_deferred", wakeReasonCode: "hmux_input_draft_pending" },
      observation: {
        timeline: {
          stage: "queued",
          queuedAtMs: t0,
          wake: { state: "queued", reasonCode: "hmux_input_draft_pending" },
          wokeAtMs: null,
          readAtMs: null,
          unreadMs: 20 * 60_000,
          unreadLimitMs: 15 * 60_000,
          overdue: true,
        },
      },
    });
  });

  it("alerts mid-wait when a Chat message crosses --unread-limit before --timeout expires", async () => {
    const t0 = 1_700_000_000_000;
    let elapsed = 0;
    const options = parseWaitArguments(["--message", "/private/chat.json", "--timeout", "600", "--unread-limit", "5m"]);
    const report = await collectWait(options, {
      backend,
      tracking: {
        apiVersion: "dure.chat-input-tracking/v1",
        backendId: "local",
        agentId: "agent-chat",
        interactionSessionId: "conv-1",
        messageIds: { direct: "m1", queued: "m2" },
        cursor: { epoch: "e1", sequence: 1 },
        runningTurn: null,
        sentAtMs: t0,
      },
      now: () => elapsed,
      wallNow: () => t0 + elapsed,
      pause: async (ms) => { elapsed += Math.max(ms, 60_000); },
      queryMessage: async () => ({
        receipt: { kind: "chat_input", agentId: "agent-chat", interactionSessionId: "conv-1", inputId: "m1", turnId: null, state: "queued" },
      }),
    });
    expect(report).toMatchObject({
      state: "failed",
      exitCode: 1,
      error: { code: "wait_message_unread_overdue", message: expect.stringContaining("past the 5m limit") },
      observation: { timeline: { stage: "queued", overdue: true, unreadLimitMs: 5 * 60_000 } },
    });
    expect(elapsed).toBeLessThan(600_000);
  });

  it("prints the Timeline line in text mode for dure wait --message --timeout 0 and rejects --unread-limit on non-message waits", async () => {
    expect(() => parseWaitArguments(["worker", "--unread-limit", "15m"]))
      .toThrow("--unread-limit goes with dure wait --message RECEIPT_PATH, not with dure wait AGENT.");
    expect(() => parseWaitArguments(["--message", "/private/r.json", "--unread-limit", "0m"]))
      .toThrow(/--unread-limit takes a duration/);

    const root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-timeline-wait-"));
    roots.push(root);
    const receiptPath = writeMessageTracking({
      environment: { DURE_HOME: root },
      name: "message-1",
      value: {
        apiVersion: MESSAGE_TRACKING,
        name: "worker",
        backendId: "local",
        session: {
          sessionId: "session-1", workspaceId: "ws-1", runnerPrincipal: "owner",
          runnerInstance: "runner", channelEpoch: "1", hostInstanceId: "host", terminalEpoch: "epoch",
        },
        query: { interactionId: "message.1", readCapability: "cap-1" },
      },
    });

    const output = vi.fn();
    const t0 = Date.now() - 120_000;
    const code = await runWaitCommand(["--message", receiptPath, "--timeout", "0"], {
      resolveContext: async () => ({
        backend,
        queryMessage: async () => ({
          receipt: {
            interactionId: "message.1",
            acceptedAtMs: t0,
            observed: false,
            acknowledged: false,
            wakeTurnStarted: false,
            deliveries: [{
              queuedAtMs: t0, observedAtMs: null, acknowledgedAtMs: null,
              delivery: { receiptId: "d1", state: "queued", wake: { state: "triggered", updatedAtMs: t0 + 1_000 } },
            }],
          },
        }),
      }),
      output,
    });
    expect(code).toBe(124);
    const printed = output.mock.calls.map(([line]) => line).join("");
    expect(printed).toContain("Timeline: queued ");
    expect(printed).toContain("woke ");
    expect(printed).toContain("unread (");
  });

  it("keeps 500ms backoff on transient timeouts after --unread-limit and does not fail acknowledged waits once read", async () => {
    const t0 = 1_700_000_000_000;
    let elapsed = 0;
    let wallOffset = 200;
    const pauses = [];
    let calls = 0;
    const unreadReceipt = {
      receipt: {
        interactionId: "message.1", acceptedAtMs: t0, observed: false, acknowledged: false,
        deliveries: [{ queuedAtMs: t0, observedAtMs: null, acknowledgedAtMs: null, delivery: { receiptId: "d1", state: "queued", wake: { state: "triggered", updatedAtMs: t0 + 100 } } }],
      },
    };
    const report = await collectWait(
      parseWaitArguments(["--message", "/private/r.json", "--timeout", "5", "--unread-limit", "1s"]),
      {
        backend,
        tracking: { name: "worker", query: { interactionId: "message.1" } },
        now: () => elapsed,
        wallNow: () => t0 + wallOffset,
        pause: async (ms) => {
          pauses.push(ms);
          elapsed += ms;
          // Jump past the 1s unread limit after poll 1 populated observation.
          wallOffset = Math.max(wallOffset + ms, 2_000);
        },
        queryMessage: async () => {
          calls += 1;
          if (calls === 1) return unreadReceipt;
          if (calls === 2) throw Object.assign(new Error("timeout"), { code: "backend_transport_timeout" });
          return unreadReceipt;
        },
      },
    );
    // Poll 1 sleeps 500ms (800ms left until limit), then poll 2 hits a transient
    // timeout AFTER the limit is already crossed and still backs off 500ms (not 1ms).
    expect(pauses).toEqual([500, 500]);
    expect(report).toMatchObject({ state: "failed", exitCode: 1, error: { code: "wait_message_unread_overdue" } });

    // Waiting for --until acknowledged with --unread-limit does not falsely alert once already observed.
    const alreadyRead = await collectWait(
      parseWaitArguments(["--message", "/private/r.json", "--until", "acknowledged", "--timeout", "0", "--unread-limit", "1m"]),
      {
        backend,
        tracking: { name: "worker", query: { interactionId: "message.1" } },
        wallNow: () => t0 + 600_000,
        queryMessage: async () => ({
          receipt: {
            interactionId: "message.1", acceptedAtMs: t0, observed: true, acknowledged: false,
            deliveries: [{ queuedAtMs: t0, observedAtMs: t0 + 5_000, acknowledgedAtMs: null, delivery: { receiptId: "d1", state: "observed", wake: { state: "triggered", updatedAtMs: t0 + 100 } } }],
          },
        }),
      },
    );
    expect(alreadyRead).toMatchObject({
      state: "unknown", exitCode: 124, error: { code: "wait_timeout" },
      observation: { timeline: { stage: "read", overdue: false } },
    });
  });

  it("requires names across every batch in readAgentNames", async () => {
    const ids = Array.from({ length: 130 }, (_, index) => `agent-${String(index).padStart(4, "0")}`);
    let batch = 0;
    const namedBackend = {
      profile: { id: "local", expected: { capabilities: ["agent_manager.v1", "agent_name.v1"] } },
      transportOptions: {},
    };
    const requestBackend = async (_profile, req) => {
      batch += 1;
      return {
        result: {
          schemaVersion: 1,
          unread: [],
          links: req.body.agentIds.map((agentId) => ({ agentId })),
          ...(batch === 1 ? { names: Object.fromEntries(req.body.agentIds.map((id) => [id, `n-${id}`])) } : {}),
        },
      };
    };
    const full = await readAgentManagerLinks(namedBackend, ids, { requestBackend });
    expect(full.links.size).toBe(130);
    expect(full.names).toBeNull();
    batch = 0;
    expect(await readAgentNames(namedBackend, ids, { requestBackend })).toBeNull();
  });
});
