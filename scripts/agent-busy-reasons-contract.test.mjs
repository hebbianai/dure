import { expect, test } from "vitest";
import { AGENT_BUSY_REASONS, isSourceBusyRefusal } from "../cli/lib/contracts/agent-busy-reasons.mjs";
import { withSourceBusyGuidance } from "../cli/lib/runtime-source-busy.mjs";

// The backend names why a session is too busy for an idle-only change with
// these reason codes. Rust's `AgentBusyReason` test reads the same module, so
// the list, the CLI's guidance and the desktop app can't drift apart (#2662).

const refusal = (code, reasonCode) => Object.assign(new Error("refused"), { code, reasonCode });

test("a session is busy before admission, or when the stop kept it for a busy reason", () => {
  expect(AGENT_BUSY_REASONS.length).toBeGreaterThan(0);
  expect(new Set(AGENT_BUSY_REASONS).size).toBe(AGENT_BUSY_REASONS.length);
  expect(isSourceBusyRefusal("agent_runtime_source_busy")).toBe(true);
  for (const reason of AGENT_BUSY_REASONS) {
    expect(isSourceBusyRefusal("agent_runtime_source_busy", reason), reason).toBe(true);
    expect(isSourceBusyRefusal("agent_runtime_source_retained", reason), reason).toBe(true);
    expect(isSourceBusyRefusal("agent_runtime_stale_generation", reason), reason).toBe(false);
  }
  for (const other of [undefined, "", "managed_provider_recovery_pending", 7, "toString"]) {
    expect(isSourceBusyRefusal("agent_runtime_source_retained", other), String(other)).toBe(false);
  }
});

test("the CLI names every busy reason in its own words", () => {
  const generic = withSourceBusyGuidance(refusal("agent_runtime_source_busy", "agent_unknown_reason"), "codex").message;
  for (const reason of AGENT_BUSY_REASONS) {
    expect(withSourceBusyGuidance(refusal("agent_runtime_source_busy", reason), "codex").message, reason)
      .not.toBe(generic);
    expect(withSourceBusyGuidance(refusal("agent_runtime_source_retained", reason), "codex").message, reason)
      .not.toBe(withSourceBusyGuidance(refusal("agent_runtime_source_retained", "agent_unknown_reason"), "codex").message);
  }
});
