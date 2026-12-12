import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { waitingPrompts } from "../cli/lib/contracts/agent-prompt-take-up.mjs";

// dure-app's waiting_prompts reads the same table, so the desktop chat,
// dure transcript and the phone's hub projection show the same messages as held.
const vectors = JSON.parse(
  readFileSync(new URL("../crates/dure-app/testdata/waiting-prompts-v1.json", import.meta.url), "utf8"),
);

describe("prompts the agent has not taken up", () => {
  it("reads the shared table", () => {
    expect(vectors.schemaVersion).toBe(1);
    expect(vectors.cases.length).toBeGreaterThan(0);
  });

  it.each(vectors.cases)("$case", ({ activeTurn, rows, waiting }) => {
    expect([...waitingPrompts({ rows, activeTurn })].sort()).toEqual(waiting);
  });
});
