import { describe, expect, it } from "vitest";
import { parseLocalApiHealth } from "../cli/lib/contracts/local-api-health.mjs";

const failure = { atUnixMs: 1_790_000_000_000, reason: "Too many open files (os error 24)",
  openDescriptors: 256, threads: 41 };
const health = { state: "failed", restarts: 2, consecutiveFailures: 12, skippedProbes: 4,
  lastFailure: failure };

describe("local API listener health projection", () => {
  it("keeps the listener's state, restarts and last failure while dropping other fields", () => {
    expect(parseLocalApiHealth({ ...health, secret: "private",
      lastFailure: { ...failure, detail: "private" } })).toEqual(health);
    const serving = { state: "serving", restarts: 0, consecutiveFailures: 0, skippedProbes: 0,
      lastFailure: null };
    expect(parseLocalApiHealth(serving)).toEqual(serving);
  });

  it("keeps a failure whose counts the OS did not report", () => {
    const unknown = { ...failure, openDescriptors: null, threads: null };
    expect(parseLocalApiHealth({ ...health, lastFailure: unknown })?.lastFailure).toEqual(unknown);
  });

  it("bounds the reason in code points, as the app does", () => {
    const astral = "\u{1F600}".repeat(512);
    expect(parseLocalApiHealth({ ...health, lastFailure: { ...failure, reason: astral } })
      ?.lastFailure.reason).toBe(astral);
    expect(parseLocalApiHealth({ ...health, lastFailure: { ...failure, reason: `${astral}x` } }))
      .toBeNull();
  });

  it.each([
    { state: "restoring" }, { restarts: -1 }, { restarts: 1.5 }, { consecutiveFailures: "3" },
    { skippedProbes: undefined },
    { lastFailure: { ...failure, atUnixMs: 8.64e15 + 1 } },
    { lastFailure: undefined }, { lastFailure: { ...failure, reason: "" } },
    { lastFailure: { ...failure, reason: "line one\nline two" } },
    { lastFailure: { ...failure, reason: "x".repeat(513) } },
    { lastFailure: { ...failure, atUnixMs: -1 } },
    { lastFailure: { ...failure, openDescriptors: -1 } },
    { lastFailure: { ...failure, threads: 0x1_0000_0000 } },
  ])("refuses invalid listener health %j", (override) => {
    expect(parseLocalApiHealth({ ...health, ...override })).toBeNull();
  });

  it("treats an older app without listener health as unknown", () => {
    expect(parseLocalApiHealth(undefined)).toBeNull();
  });
});
