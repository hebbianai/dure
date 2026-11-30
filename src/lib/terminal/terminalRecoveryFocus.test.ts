import { describe, expect, it } from "vitest";
import { TerminalRecoveryFocusTracker } from "@/lib/terminal/terminalRecoveryFocus";

describe("TerminalRecoveryFocusTracker", () => {
  it("invalidates a pending restore when another split receives focus intent", () => {
    const tracker = new TerminalRecoveryFocusTracker();
    const snapshot = tracker.snapshot();

    tracker.markFocusIntent();

    expect(tracker.unchanged(snapshot)).toBe(false);
  });
});
