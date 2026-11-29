import assert from "node:assert/strict";
import { copyFileSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { appWindowId, captureAppWindow } from "./lib/app-window-capture.mjs";
import { waitForQaLogReceipt } from "./lib/qa-log-receipt.mjs";

const proof = process.env.DURE_QA_WORK_VIEW_WINDOWS_PROOF;
const stage = process.env.DURE_QA_WORK_VIEW_WINDOWS_STAGE ?? "after";
const evidence = process.env.DURE_QA_EVIDENCE_DIR;
const stateRoot = process.env.DURE_QA_STATE_ROOT;
const home = process.env.HOME;
assert.ok(proof && evidence && stateRoot && home, "Run through work-view-windows-smoke.sh");
assert.ok(home.startsWith(`${stateRoot}/`), "QA HOME must stay inside its state root");
const fixture = JSON.parse(readFileSync(join(home, "work-view-windows-fixture.json"), "utf8"));

const PHASES = ["ended-light", "ended-dark", "live-light", "live-dark"];

function receipt(phase, timeoutMs = 300_000) {
  return waitForQaLogReceipt(`work-view-windows-${phase}`, proof, {
    timeoutMs, failedName: "work-view-windows-failed",
  });
}

/** After the change the desktop window reads what the main window does and
 * shows each conversation; before it, it reads Status unavailable and shows
 * the empty state, while the main window reads the same agents correctly. */
function verify(phase, facts) {
  const ended = fixture.ended;
  if (stage === "before") {
    assert.equal(facts.displayStates[fixture.live], "unknown", `${phase}: the live agent's state`);
    for (const id of ended) assert.equal(facts.displayStates[id], "unknown", `${phase}: ${id}'s state`);
    assert.ok(facts.noConversation, `${phase}: the detail shows a conversation`);
    return;
  }
  assert.equal(facts.displayStates[fixture.live], "working", `${phase}: the live agent's state`);
  assert.equal(facts.observed[fixture.live], true, `${phase}: the live agent is not observed`);
  for (const id of ended) {
    assert.equal(facts.displayStates[id], "exited", `${phase}: ${id}'s state`);
    assert.equal(facts.agentActivity[id], "exited", `${phase}: ${id}'s recorded exit`);
  }
  assert.ok(facts.conversationShown, `${phase}: the conversation does not show`);
  assert.ok(!facts.noConversation, `${phase}: the empty state shows`);
}

// A cold worktree spends minutes in Vite dependency reloads before the probe runs.
const main = await receipt("main-ready", 900_000);
assert.equal(main.displayStates[fixture.live], "working", "The main window does not read the live agent working");
for (const id of fixture.ended) assert.equal(main.displayStates[id], "exited", `The main window does not read ${id} exited`);
await receipt("desktop-ready", 300_000);
writeFileSync(join(home, "work-view-windows-main-ready"), "");

// The desktop window is the larger one.
const windowId = appWindowId();
const reports = {};
const images = [];
const artifacts = process.env.DURE_QA_ARTIFACT_ROOT ?? "artifacts/qa";
const imageDir = join(artifacts, `work-view-windows-${stage}-${proof}`);
mkdirSync(imageDir, { recursive: true });
for (const phase of PHASES) {
  reports[phase] = await receipt(phase);
  const name = `${stage}-${phase}.png`;
  // An off-screen WKWebView window composites after the DOM settles.
  await delay(1_000);
  captureAppWindow(windowId, join(evidence, name));
  copyFileSync(join(evidence, name), join(imageDir, name));
  images.push(name);
  writeFileSync(join(home, `work-view-windows-captured-${phase}`), "");
}
await receipt("done");

const failures = [];
for (const phase of PHASES) {
  try {
    assert.equal(reports[phase].dark, phase.endsWith("-dark"), `${phase}: wrong theme`);
    verify(phase, reports[phase]);
  } catch (error) {
    failures.push(error.message);
  }
}
const report = { stage, result: failures.length === 0 ? "passed" : "failed", failures, images, main, reports };
writeFileSync(join(evidence, "work-view-windows.json"), JSON.stringify(report, null, 2));
writeFileSync(join(imageDir, "work-view-windows.json"), JSON.stringify(report, null, 2));
assert.deepEqual(failures, [], JSON.stringify(failures));
console.log(`PASS: Work view in a desktop window (${stage}) in light and dark`, { imageDir });
