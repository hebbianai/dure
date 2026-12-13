import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { claudeSummaryText } from "../crates/dure-app/control-plane/provider-drivers/claude/claude-compaction.mjs";

// dure-provider-transcript's conversation_summary reads the same table, so a
// terminal agent's conversation and a Chat agent's show the same summary.
const vectors = JSON.parse(
  readFileSync(
    new URL("../crates/dure-app/provider-transcript/testdata/claude-compaction-summary-v1.json", import.meta.url),
    "utf8",
  ),
);

describe("Claude Code's summary of a compacted conversation", () => {
  it("reads the shared table", () => {
    expect(vectors.schemaVersion).toBe(1);
    expect(vectors.cases.length).toBeGreaterThan(0);
  });

  it.each(vectors.cases)("$case", ({ recorded, shown }) => {
    expect(claudeSummaryText(recorded)).toBe(shown);
  });
});
