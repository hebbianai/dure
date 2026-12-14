import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { readConversationSummary, summarizedPrompt } from "../cli/lib/contracts/conversation-summary.mjs";

// dure-app's SummarizedPrompts reads the same table, so the desktop chat,
// dure transcript and the phone's chat leave out the same typed commands.
const vectors = JSON.parse(
  readFileSync(new URL("../crates/dure-app/testdata/summarized-prompts-v1.json", import.meta.url), "utf8"),
);

describe("prompts a compaction's summary stands for", () => {
  it("reads the shared table", () => {
    expect(vectors.schemaVersion).toBe(1);
    expect(vectors.cases.length).toBeGreaterThan(0);
  });

  it.each(vectors.cases)("$case", ({ rows, summarized }) => {
    const read = rows.map(({ cursor, item }) => ({
      cursor,
      item: { ...item, body: readConversationSummary(item.body) },
    }));
    const stands = summarizedPrompt(read);
    expect(read.filter(({ item }) => stands(item)).map(({ item }) => item.itemId)).toEqual(summarized);
  });
});
