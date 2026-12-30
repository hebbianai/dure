import assert from "node:assert/strict";
import test from "node:test";
import { AUTO_HELP, validWorkLevels, workLevels, WORK_LEVEL_HELP } from "./contracts/work-levels.mjs";

const doc = (levels) => ({ schemaVersion: 1, revision: 7, levelRevisions: { hard: 5, easy: 0, medium: 7 }, levels });
const choice = (effort) => ({ providerId: "future-service", model: "future/a[1m]", effort });

test("a display read preserves missing, deliberately empty and unknown choices", () => {
  const saved = doc({ hard: [], medium: [
    choice({ kind: "fixed", value: "future" }),
    choice({ kind: "auto", low: "high", high: "new-level" }),
    choice({ kind: "adaptive", rule: { bands: [1, 2] } }),
  ] });
  saved.levelRevisions.future = 6;
  saved.levels.future = [{ ...choice({ kind: "future" }), detail: { flags: [1] } }];
  saved.newSetting = { keep: true };
  const before = structuredClone(saved);
  assert.equal(validWorkLevels(saved), true);
  assert.deepEqual(saved, before);
});

test("the CLI explains Auto separately from each kind of work", () => {
  assert.equal(AUTO_HELP, "Takes the service with the most usage left.");
  assert.deepEqual(workLevels.map((level) => WORK_LEVEL_HELP[level]), [
    "For difficult work, such as design, hard bugs and large changes.",
    "For everyday work.",
    "For small, quick jobs.",
  ]);
});

test("a missing effort endpoint or malformed list cannot be mistaken for a reset", () => {
  for (const value of [doc({ hard: null }), doc({ other: [] }), { ...doc({}), revision: 6 }, { ...doc({}), revision: -1 },
    doc({ easy: [choice({ kind: "fixed" })] }), doc({ medium: [choice({ kind: "auto", low: "high" })] })]) {
    assert.equal(validWorkLevels(value), false);
  }
});
