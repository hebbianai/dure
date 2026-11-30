import assert from "node:assert/strict";
import { copyFileSync, mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { appWindowId, captureAppWindow } from "./lib/app-window-capture.mjs";
import { waitForQaLogReceipt } from "./lib/qa-log-receipt.mjs";

const proof = process.env.DURE_QA_HELD_PROMPTS_PROOF;
const evidence = process.env.DURE_QA_EVIDENCE_DIR;
const stateRoot = process.env.DURE_QA_STATE_ROOT;
const home = process.env.HOME;
assert.ok(proof && evidence && stateRoot && home, "Run through held-prompts-wait-smoke.sh");
assert.ok(home.startsWith(`${stateRoot}/`), "QA HOME must stay inside its state root");

const PHASES = ["empty-light", "empty-dark", "few-light", "few-dark", "many-light", "many-dark"];

function receipt(phase, timeoutMs = 240_000) {
  return waitForQaLogReceipt(`held-prompts-wait-${phase}`, proof, {
    timeoutMs, failedName: "held-prompts-wait-failed",
  });
}

/** Within the grace the agent only counts its held messages: nobody is
 * called. Past it, Needs you and the Work view list each agent the Host
 * waits on, saying how many messages its unsent text holds. */
function verify(phase, facts) {
  assert.equal(facts.dark, phase.endsWith("dark"), `${phase}: wrong theme`);
  for (const id of facts.held) {
    assert.equal(facts.rows[id].nextUp, null, `${phase}: ${id} is in Needs you within its grace`);
    assert.ok(!facts.rows[id].work?.includes(facts.copy[id]), `${phase}: ${id}'s row speaks of a wait within its grace`);
  }
  if (facts.raised.length === 0) {
    assert.equal(facts.chip, null, `${phase}: Next up shows while nobody waits`);
    return;
  }
  for (const { id } of facts.raised) {
    assert.ok(facts.rows[id].nextUp?.includes(facts.copy[id]), `${phase}: Needs you does not say what ${id}'s text holds: ${facts.rows[id].nextUp}`);
    assert.ok(facts.rows[id].work?.includes(facts.copy[id]), `${phase}: the Work view row does not say what ${id}'s text holds: ${facts.rows[id].work}`);
    for (const where of ["nextUp", "work"]) {
      assert.ok(!facts.rows[id][where].includes(facts.inputWait), `${phase}: ${id}'s ${where} row says it waits for input: ${facts.rows[id][where]}`);
    }
  }
}

await receipt("started", 480_000);
const windowId = appWindowId();
const images = [];
const reports = {};
const artifacts = process.env.DURE_QA_ARTIFACT_ROOT ?? "artifacts/qa";
const imageDir = join(artifacts, `held-prompts-wait-${proof}`);
mkdirSync(imageDir, { recursive: true });
for (const phase of PHASES) {
  reports[phase] = await receipt(phase);
  // An off-screen WKWebView window composites after the DOM settles.
  await delay(1_000);
  const name = `${phase}.png`;
  captureAppWindow(windowId, join(evidence, name));
  copyFileSync(join(evidence, name), join(imageDir, name));
  images.push(name);
  writeFileSync(join(home, `held-prompts-captured-${phase}`), "");
}
await receipt("done");

const failures = [];
for (const phase of PHASES) {
  try {
    verify(phase, reports[phase]);
  } catch (error) {
    failures.push(error.message);
  }
}
const report = { result: failures.length === 0 ? "passed" : "failed", failures, images, reports };
writeFileSync(join(evidence, "held-prompts-wait.json"), JSON.stringify(report, null, 2));
writeFileSync(join(imageDir, "held-prompts-wait.json"), JSON.stringify(report, null, 2));
assert.deepEqual(failures, [], JSON.stringify(failures));
console.log("PASS: within the grace held messages call nobody; past it Needs you and the Work view say how many messages unsent text holds, in light and dark", { imageDir });
