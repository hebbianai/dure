import { describe, expect, it } from "vitest";
import { agentRuntimeChangeOutcome, agentRuntimeSelectionChange } from "../cli/lib/contracts/agent-runtime.mjs";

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

describe("a change of mode, login or launch settings, as `dure runs switch-account` and the app read it (#2662)", () => {
  const work = { kind: "credential_reference", reference_id: "work", credential_generation: "g2" };
  const home = { ...work, reference_id: "home" };
  const switchToWork = agentRuntimeSelectionChange({ sourceRevision: 7, interactionProfile: "structured_protocol",
    executionProfile: work, launchSelection: { model: "m2", effort: null, permissionMode: "default" } });
  const runs = (selectionRevision, executionProfile, extra = {}) => ({ schemaVersion: 1, state: "stable",
    receipt: { selectionRevision, executionProfile, authority: { interactionProfile: "structured_protocol" },
      model: "m2", permissionMode: "default", ...extra } });
  const under = (targetExecutionProfile, targetInteractionProfile = "structured_protocol") => ({ schemaVersion: 1,
    state: "transitioning", stage: "admitted", operationId: "op-1", targetInteractionProfile, targetExecutionProfile });

  it.each([
    ["on the new login", runs(8, work), "completed"],
    // A later revision may be another change's, ending on the same targets.
    ["on it after a later change", runs(9, work), "unknown"],
    ["still on the old login", runs(7, home), "not_changed"],
    // Nothing changed: it ran so at the revision the switch was asked from.
    ["on the new login already when asked", runs(7, work), "not_changed"],
    ["on the new login but in Terminal", runs(8, work, { authority: { interactionProfile: "native_cli" } }), "unknown"],
    ["on the new login with another model", runs(8, work, { model: "m1" }), "unknown"],
    ["on the new login with an effort set", runs(8, work, { effort: "high" }), "unknown"],
    ["on the new login in another permission mode", runs(8, work, { permissionMode: "plan" }), "unknown"],
    ["on another login since", runs(8, home), "unknown"],
    ["switching to the new login", under(work), "under_way"],
    ["switching to another login", under(home), "unknown"],
    ["changing mode instead", under(work, "native_cli"), "unknown"],
  ])("%s", (_, observed, outcome) => {
    expect(agentRuntimeChangeOutcome(observed, switchToWork)).toBe(outcome);
  });

  it("keeps the settings it does not name", () => {
    const toChat = agentRuntimeSelectionChange({ sourceRevision: 7, interactionProfile: "structured_protocol" });
    expect(agentRuntimeChangeOutcome(runs(8, home, { model: "m9", effort: "low", permissionMode: "plan" }), toChat))
      .toBe("completed");
    expect(agentRuntimeChangeOutcome(under(home), toChat)).toBe("under_way");
  });
});
