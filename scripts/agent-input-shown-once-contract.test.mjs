import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { inputTakenAgain, showInputOnce } from "../cli/lib/contracts/agent-input-shown-once.mjs";

// dure-app's input_shown_once reads the same table, so the desktop chat, dure
// transcript and the phone's hub projection leave the same rows out.
const vectors = JSON.parse(
  readFileSync(new URL("../crates/dure-app/testdata/input-shown-once-v1.json", import.meta.url), "utf8"),
);

describe("input the journal holds under two IDs", () => {
  it("reads the shared table", () => {
    expect(vectors.schemaVersion).toBe(1);
    expect(vectors.cases.length).toBeGreaterThan(0);
  });

  it.each(vectors.cases)("shows once: $case", ({ rows, queued, leftOut, queuedAgain }) => {
    const once = showInputOnce(rows, queued.map((clientMessageId) => ({ clientMessageId })));
    expect(rows.filter((row) => !once.rows.includes(row)).map(({ item }) => item.itemId)).toEqual(leftOut);
    expect([...once.queuedAgainRows.keys()].sort()).toEqual(queuedAgain);
  });

  // The table has no column for a reader that shows no queue. Such a reader
  // leaves out no more than the table's readers do, and only words a later row
  // that stays still holds.
  it.each(vectors.cases)("with no queue to show, leaves out only what a later row holds: $case", ({ rows, leftOut }) => {
    const taken = inputTakenAgain(rows);
    for (const row of taken) {
      expect(leftOut).toContain(row.item.itemId);
      const words = row.item.body.markdown;
      if (typeof words !== "string") continue;
      expect(
        rows.some(
          (later) =>
            !taken.has(later) &&
            later.cursor.sequence > row.cursor.sequence &&
            later.item.body.markdown?.includes(words),
        ),
      ).toBe(true);
    }
  });

  it("with no queue to show, leaves a message out where a turn took its copy and not where it waits", () => {
    const leaving = vectors.cases.filter(({ rows }) => inputTakenAgain(rows).size > 0).map((entry) => entry.case);
    expect(leaving).toContain("a turn took the copy");
    expect(leaving).toContain("two messages of one cut turn were queued again");
    expect(leaving).toContain("a turn took the copy of a follow-up whose steer was refused");
    expect(leaving).not.toContain("a person's follow-up whose steer was refused waits as its copy");
    expect(leaving).not.toContain("the copy waits, as its queue row says");
    expect(leaving).not.toContain("the copy left the queue unsent");
  });
});
