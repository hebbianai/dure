import { describe, expect, it } from "vitest";
import { agentRuntimeChangeOutcome } from "../cli/lib/contracts/agent-runtime.mjs";

/** A change asked from revision 7, whose operation is `move-1`. */
const change = {
  sourceRevision: 7,
  ours: (observed) => observed.operationId === "move-1",
  done: (observed) => observed.receipt.transitionLineage?.operationId === "move-1",
};
const transitioning = (operationId, stage) => ({ schemaVersion: 1, state: "transitioning", operationId, stage });
const stable = (selectionRevision, operationId) => ({ schemaVersion: 1, state: "stable",
  receipt: { selectionRevision, ...(operationId ? { transitionLineage: { operationId } } : {}) } });
const closed = (stage, selectionRevision, closedBy) => ({ schemaVersion: 1, state: "closed", stage,
  source: { selectionRevision, interactionProfile: "native_cli" }, ...(closedBy ? { closedBy } : {}) });

describe("a change's outcome, read once after a refusal that leaves it open (#2662, #2877)", () => {
  it.each([
    ["admitted", transitioning("move-1", "admitted"), "under_way"],
    ["stopped its source", transitioning("move-1", "source_stopped"), "under_way"],
    ["started its target", transitioning("move-1", "target_started"), "under_way"],
    ["parked for repair", transitioning("move-1", "repair_required"), "repair_required"],
    ["in a stage it does not know", transitioning("move-1", "source_retained"), "unknown"],
    ["another change under way", transitioning("move-2", "admitted"), "unknown"],
    ["done", stable(8, "move-1"), "completed"],
    ["as it was", stable(7), "not_changed"],
    ["as it was after another, older change", stable(7, "switch-1"), "not_changed"],
    ["changed by another change since", stable(8, "switch-1"), "unknown"],
    ["stopped as it was", closed("stopped", 7), "not_changed"],
    ["stopped as it was by a runtime stop", closed("stopped", 7, "runtime_stop"), "not_changed"],
    // A removed Agent admits no change, so nothing can be made again.
    ["removed as it was", closed("stopped", 7, "agent_removal"), "unknown"],
    ["stopped at another revision", closed("stopped", 8), "unknown"],
    ["stopping", closed("admitted", 7), "unknown"],
    ["unmanaged", { schemaVersion: 1, state: "unmanaged" }, "unknown"],
    ["of another schema", { ...stable(7), schemaVersion: 2 }, "unknown"],
    ["not read", undefined, "unknown"],
  ])("%s", (_, observed, outcome) => {
    expect(agentRuntimeChangeOutcome(observed, change)).toBe(outcome);
  });
});
