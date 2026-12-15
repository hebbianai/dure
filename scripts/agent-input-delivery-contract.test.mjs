import { readFileSync } from "node:fs";
import { describe, expect, it, vi } from "vitest";
import {
  agentInputOutcome,
  isTurnBoundaryRefusal,
  settleAgentInput,
} from "../cli/lib/contracts/agent-input-delivery.mjs";

// `dure send` without the app and the desktop chat's senders settle input at a
// turn boundary by this rule, the one the backend's own input follows. The
// phone hub's copy is held to the same table
// (crates/dure-app/phone-hub/src/agent_chat_delivery.rs).
const vectors = JSON.parse(
  readFileSync(new URL("../crates/dure-app/testdata/agent-input-delivery-v1.json", import.meta.url), "utf8"),
);
const record = ({ kind, state, turnId, clientMessageId }) => ({ kind, state, intent: { clientMessageId, turnId } });

describe("what the conversation's record of one input says", () => {
  it.each(vectors.records.map((row) => [row.case, row]))("%s", (_case, { input, outcome }) => {
    expect(agentInputOutcome(record(input), vectors.sent)).toEqual(outcome);
  });

  it("reads a steer, which starts no turn, as steered", () => {
    const steer = record({ kind: "turn", state: "accepted", turnId: "turn-running", clientMessageId: "message-1" });
    expect(agentInputOutcome(steer, { ...vectors.sent, turnId: null })).toEqual({ delivery: "steered" });
  });
});

describe("an input at a turn boundary", () => {
  it.each(vectors.settles.map((row) => [row.case, row]))("%s", async (_case, row) => {
    const steps = { kept: vi.fn(async () => row.kept), enqueue: vi.fn(async () => ({ delivery: "queued" })) };
    expect(await settleAgentInput(row.written, steps)).toEqual(row.outcome);
    expect(steps.kept).toHaveBeenCalledTimes(row.readsKept ? 1 : 0);
    expect(steps.enqueue).toHaveBeenCalledTimes(row.queues ? 1 : 0);
  });

  it("names the refusals it settles", () => {
    expect(["agent_conversation_steer_unsupported", "agent_conversation_runtime_unavailable",
      "agent_conversation_conflict", "agent_conversation_provider_failed"].every(isTurnBoundaryRefusal)).toBe(true);
    expect(isTurnBoundaryRefusal("agent_conversation_not_found")).toBe(false);
  });
});
