import assert from "node:assert/strict";
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { appWindowId, captureAppWindow } from "./lib/app-window-capture.mjs";
import { waitForQaLogReceipt } from "./lib/qa-log-receipt.mjs";

const proof = process.env.DURE_QA_WORK_VIEW_FOLDS_PROOF;
const evidence = process.env.DURE_QA_EVIDENCE_DIR;
const stateRoot = process.env.DURE_QA_STATE_ROOT;
const home = process.env.HOME;
assert.ok(proof && evidence && stateRoot && home, "Run through work-view-folds-smoke.sh");
assert.ok(home.startsWith(`${stateRoot}/`), "QA HOME must stay inside its state root");

function receipt(phase, timeoutMs = 240_000) {
  return waitForQaLogReceipt(`work-view-folds-${phase}`, proof, {
    timeoutMs, failedName: "work-view-folds-failed",
  });
}

let windowId;
function capture(name) {
  windowId ??= appWindowId();
  captureAppWindow(windowId, join(evidence, name));
  return name;
}

const folds = (facts) => facts.folds.map(({ label, open, section }) => [section, label, open]);
const foldRows = (facts, section, label) =>
  facts.folds.find((fold) => fold.section === section && fold.label.startsWith(label))?.rows;
// The rows at a group's top level outside its folds; an open lead's agents stand a level in.
const open = (facts) => facts.rows.filter((row) => !row.folded && row.level === 0).map((row) => row.key);

// A cold worktree spends minutes in Vite dependency reloads before the probe runs.
await receipt("ready", 600_000);
const results = {};
const images = [];
for (const scene of ["empty", "few", "many", "catchtype", "catchtype-idle"]) {
  for (const theme of ["light", "dark"]) {
    const phase = `${scene}-${theme}`;
    const facts = await receipt(phase, 300_000);
    assert.equal(facts.dark, theme === "dark", `${phase}: theme`);
    results[phase] = facts;
    images.push(capture(`${phase}.png`));
    writeFileSync(join(home, `captured-${phase}`), "");
  }
}

const empty = results["empty-light"];
const few = results["few-light"];
const many = results["many-light"];
const catchtype = results["catchtype-light"];
const catchtypeIdle = results["catchtype-idle-light"];
assert.equal(empty.empty, true, "No agents: the list offers the empty state");

// The agent asked something ten minutes ago stays; the one asked three hours ago folds as idle.
assert.deepEqual(folds(few), [
  ["dure", "Idle · 1", false],
  ["dure", "Ended · 1", false],
  ["api", "Ended · 1", false],
]);
assert.deepEqual(open(few), ["few-lead", "few-login"]);

assert.deepEqual(folds(many), [
  ["dure", "Idle · 3", true],
  ["dure", "Ended · 2", false],
  ["api", "Ended · 2", false],
  ["docs", "Ended · 2", false],
  ["website", "Idle · 1", false],
]);
// Most recently active first; an agent whose activity nobody saw comes last.
assert.deepEqual(foldRows(many, "dure", "Idle"), ["many-tokens", "many-motion", "many-import"]);
// The lead keeps its ended worker open; the starting agent is unknown, never ended or idle.
assert.equal(many.displayStates["many-starting"], "unknown");
assert.deepEqual(open(many), ["many-lead", "many-starting", "many-rate"]);
for (const key of foldRows(many, "dure", "Idle")) {
  assert.equal(many.rows.find((row) => row.key === key)?.visible, true, `${key} shows in the open fold`);
}
// The Host-exit fact the observer recorded for every agent whose session is gone.
for (const key of foldRows(many, "dure", "Ended")) assert.equal(many.agentActivity[key], "exited");

// The founder's case: imported agents read Status unavailable and fold with the resting one;
// only the working lead stays at the top level.
assert.deepEqual(open(catchtype), ["ct-lead"]);
assert.deepEqual(folds(catchtype), [
  ["catchtype", "Idle · 13", false],
  ["catchtype", "Ended · 4", false],
]);
assert.equal(catchtype.displayStates["ct-video"], "unknown");
assert.equal(foldRows(catchtypeIdle, "catchtype", "Idle")[0], "ct-resting");
assert.equal(folds(catchtypeIdle)[0][2], true, "The Idle fold opens from its summary");

await receipt("done");
writeFileSync(join(evidence, "work-view-folds.json"), JSON.stringify({ result: "passed", results, images }, null, 2));
console.log("PASS: idle and ended trees fold per project, most recently active first; working, recent and starting agents stay open", images);
