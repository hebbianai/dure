import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { claudePastedText as historyPastedText } from "../crates/dure-app/control-plane/provider-drivers/claude/agent-sdk-history.mjs";
import { claudePastedText } from "../src/lib/agents/claudePastedText.ts";

// dure-provider-transcript's claude_pasted_content reads the same table, so
// the conversation, Chat's seeded history and the desktop's prompt summaries
// take off exactly the envelope Claude Code writes around a paste.
const vectors = JSON.parse(
  readFileSync(
    new URL("../crates/dure-app/provider-transcript/testdata/claude-pasted-content-v1.json", import.meta.url),
    "utf8",
  ),
);

describe("a prompt Claude Code recorded as a paste", () => {
  it("reads the shared table", () => {
    expect(vectors.schemaVersion).toBe(1);
    expect(vectors.cases.length).toBeGreaterThan(0);
  });

  it.each(vectors.cases)("$case", ({ recorded, sent }) => {
    expect(claudePastedText(recorded)).toBe(sent);
    expect(historyPastedText(recorded)).toBe(sent);
  });
});
