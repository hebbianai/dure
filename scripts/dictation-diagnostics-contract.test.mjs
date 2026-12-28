import fs from "node:fs";
import path from "node:path";
import { describe, expect, it } from "vitest";
import {
  DICTATION_DIAGNOSTIC_FAULTS,
  parseDictationDiagnostics,
} from "../cli/lib/contracts/dictation-diagnostics.mjs";

const event = { fault: "xrun", firstSeenMs: 1, lastSeenMs: 2, count: 1 };
const report = (events) => ({ schemaVersion: 1, state: "available", events });

describe("bounded dictation diagnostic projection", () => {
  it("matches the Rust DictationFault code table 1-for-1", () => {
    const rust = fs.readFileSync(
      path.resolve("crates/dure-app/dictation/src/error.rs"),
      "utf8",
    );
    const block = rust.match(/dictation_faults!\s*\{([\s\S]*?)\n\}/)?.[1] ?? "";
    const rustCodes = [...block.matchAll(/=>\s*"([a-z_]+)"/g)].map((m) => m[1]);
    expect(rustCodes.length).toBeGreaterThan(0);
    expect([...DICTATION_DIAGNOSTIC_FAULTS]).toEqual(rustCodes);
  });

  it("keeps closed fault kinds while stripping arbitrary payloads", () => {
    expect(
      parseDictationDiagnostics({
        ...report([
          { ...event, transcript: "private spoken words", audio: [0.1, 0.2] },
        ]),
        secret: "private",
      }),
    ).toEqual(report([event]));
  });

  it("accepts every fault kind in the closed list", () => {
    for (const fault of DICTATION_DIAGNOSTIC_FAULTS) {
      expect(
        parseDictationDiagnostics(report([{ ...event, fault }])),
      ).toEqual(report([{ ...event, fault }]));
    }
  });

  it.each([
    { fault: "unknown_fault" },
    { fault: "spoken words" },
    { fault: "/Users/private" },
    { fault: "" },
    { count: 0 },
    { count: 0x1_0000_0000 },
    { lastSeenMs: 0 },
    { firstSeenMs: Number.NaN },
  ])("refuses invalid dictation evidence %j", (override) => {
    expect(
      parseDictationDiagnostics(report([{ ...event, ...override }])),
    ).toBeNull();
  });

  it("bounds reports and supports explicit older-native unavailability", () => {
    expect(
      parseDictationDiagnostics(report(Array(64).fill(event)))?.events,
    ).toHaveLength(64);
    expect(
      parseDictationDiagnostics(report(Array(65).fill(event))),
    ).toBeNull();
    expect(
      parseDictationDiagnostics({
        schemaVersion: 1,
        state: "unavailable",
        events: [],
      }),
    ).toEqual({ schemaVersion: 1, state: "unavailable", events: [] });
    expect(
      parseDictationDiagnostics({
        schemaVersion: 1,
        state: "unavailable",
        events: [event],
      }),
    ).toBeNull();
    expect(parseDictationDiagnostics(undefined)).toBeNull();
  });
});
