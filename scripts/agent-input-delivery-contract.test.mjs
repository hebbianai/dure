import { describe, expect, it, vi } from "vitest";
import {
  agentInputOutcome,
  isTurnBoundaryRefusal,
  settleAgentInput,
} from "../cli/lib/contracts/agent-input-delivery.mjs";

// `dure send` without the app and the desktop chat's senders settle input at a
// turn boundary by this rule, the one the backend's own input follows.
const sent = { clientMessageId: "message-1", turnId: "turn-new" };
const record = (kind, state, turnId = "turn-new", clientMessageId = "message-1") => ({
  kind, state, intent: { clientMessageId, turnId },
});

describe("what the conversation's record of one input says", () => {
  it.each([
    ["a new turn it accepted", record("turn", "accepted"), { delivery: "sent" }],
    ["a steer it accepted", record("turn", "accepted", "turn-running"), { delivery: "steered" }],
    ["a queued input", record("queued", "queued"), { delivery: "queued" }],
    ["a queued input it started", record("queued", "dispatched"), { delivery: "queued" }],
    ["a canceled queued input", record("queued", "canceled"), { uncertain: true }],
    ["a steer its provider refused", record("turn", "failed", "turn-running"), { failed: true, steered: true }],
    ["a new turn its provider refused", record("turn", "failed"), { failed: true, steered: false }],
    ["a turn not yet confirmed", record("turn", "prepared"), { uncertain: true }],
    ["another input's record", record("turn", "accepted", "turn-new", "message-2"), { uncertain: true }],
  ])("%s", (_case, input, outcome) => {
    expect(agentInputOutcome(input, sent)).toEqual(outcome);
  });

  it("reads a steer, which starts no turn, as steered", () => {
    expect(agentInputOutcome(record("turn", "accepted", "turn-running"), { ...sent, turnId: null }))
      .toEqual({ delivery: "steered" });
  });
});

describe("an input at a turn boundary", () => {
  const settle = (outcome, kept = null) => {
    const steps = { kept: vi.fn(async () => kept), enqueue: vi.fn(async () => ({ delivery: "queued" })) };
    return { steps, settled: settleAgentInput(outcome, steps) };
  };

  it.each([
    ["the provider has no mid-turn channel", "agent_conversation_steer_unsupported", false],
    ["the provider exited", "agent_conversation_runtime_unavailable", false],
    ["a turn started or ended under the write", "agent_conversation_conflict", true],
  ])("is queued when %s and nothing was kept", async (_case, refused, reads) => {
    const { steps, settled } = settle({ refused });
    expect(await settled).toEqual({ delivery: "queued" });
    expect(steps.kept).toHaveBeenCalledTimes(reads ? 1 : 0);
    expect(steps.enqueue).toHaveBeenCalledTimes(1);
  });

  it("is queued when the conversation kept only a steer its provider refused", async () => {
    const { steps, settled } = settle({ refused: "agent_conversation_provider_failed" },
      { failed: true, steered: true });
    expect(await settled).toEqual({ delivery: "queued" });
    expect(steps.enqueue).toHaveBeenCalledTimes(1);
  });

  it.each([
    [{ delivery: "sent" }],
    [{ uncertain: true }],
    [{ failed: true, steered: false }],
  ])("is what the conversation kept after a refusal: %o", async (kept) => {
    const { steps, settled } = settle({ refused: "agent_conversation_conflict" }, kept);
    expect(await settled).toEqual(kept);
    expect(steps.enqueue).not.toHaveBeenCalled();
  });

  it.each([
    [{ delivery: "steered" }],
    [{ uncertain: true }],
    [{ refused: "agent_conversation_not_found" }],
    [{ refused: "agent_conversation_provider_failed" }],
  ])("stays as it is otherwise: %o", async (outcome) => {
    const { steps, settled } = settle(outcome);
    expect(await settled).toEqual(outcome);
    expect(steps.enqueue).not.toHaveBeenCalled();
  });

  it("names the refusals it settles", () => {
    expect(["agent_conversation_steer_unsupported", "agent_conversation_runtime_unavailable",
      "agent_conversation_conflict", "agent_conversation_provider_failed"].every(isTurnBoundaryRefusal)).toBe(true);
    expect(isTurnBoundaryRefusal("agent_conversation_not_found")).toBe(false);
  });
});
