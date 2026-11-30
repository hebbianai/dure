import assert from "node:assert/strict";
import { copyFileSync, mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { appWindowId, captureAppWindow } from "./lib/app-window-capture.mjs";
import { waitForQaLogReceipt } from "./lib/qa-log-receipt.mjs";

const proof = process.env.DURE_QA_AGENT_STATUS_PROOF;
const evidence = process.env.DURE_QA_EVIDENCE_DIR;
const stateRoot = process.env.DURE_QA_STATE_ROOT;
const home = process.env.HOME;
assert.ok(proof && evidence && stateRoot && home, "Run through agent-status-marks-smoke.sh");
assert.ok(home.startsWith(`${stateRoot}/`), "QA HOME must stay inside its state root");

const PHASES = ["work-light", "work-dark", "team-light", "team-dark", "motion-dark", "motion-light",
  "signed-out-light", "signed-out-dark", "recovery-moving-light", "recovery-moving-dark"];
/** Frames a motion phase keeps, a third of the 2.8s breath apart. */
const MOTION_FRAMES = 9;

function receipt(phase, timeoutMs = 240_000) {
  return waitForQaLogReceipt(`agent-status-marks-${phase}`, proof, {
    timeoutMs, failedName: "agent-status-marks-failed",
  });
}

/** CSS colours as the browser serialises them, for comparing a dot with a
 * token: a hex token and an rgb() background are the same colour. */
function rgb(value) {
  const hex = /^#([0-9a-f]{6})$/iu.exec(value.trim());
  if (!hex) return value.replaceAll(" ", "");
  const [r, g, b] = [0, 2, 4].map((at) => Number.parseInt(hex[1].slice(at, at + 2), 16));
  return `rgb(${r},${g},${b})`;
}

/** Working is green and breathes, its breath locked to the document clock;
 * a team's summary mark keeps the colour and stays still; needs-you takes the
 * accent, error red; a finished turn is quiet; connecting is half-filled and
 * pulses; exited is hollow. */
function verifyMarks(phase, facts) {
  const marks = facts.marks;
  assert.ok(marks.length >= 4, `${phase}: only ${marks.length} marks on screen`);
  const tones = new Set(marks.map((mark) => mark.tone));
  for (const mark of marks) {
    const where = `${phase}: ${mark.label ?? "summary"} (${mark.row ?? "fold"})`;
    assert.equal(mark.ring === "agent-status-breathe", mark.motion === "breathe", `${where}: breathing does not follow the state`);
    assert.equal(mark.motion === "breathe", mark.tone === "live" && !mark.summary, `${where}: only a working agent's own mark breathes`);
    if (mark.motion === "breathe") {
      assert.match(mark.breathDelay, /^-?\d+ms$/u, `${where}: the breath is not locked to the document clock`);
      assert.equal(mark.ringState, "running", `${where}: the breath is paused on screen`);
    }
    // A solid mark is its tone's token; a hollow one draws only its rim.
    if (mark.tone === "live" && mark.fill === "solid")
      assert.equal(mark.background.replaceAll(" ", ""), rgb(facts.tokens["--status-run"]), `${where}: working is not the green token`);
    if (mark.tone === "attention" && mark.fill === "solid")
      assert.equal(mark.background.replaceAll(" ", ""), rgb(facts.tokens["--status-blocked"]), `${where}: needs-you is not the accent`);
    if (mark.tone === "danger")
      assert.equal(mark.background.replaceAll(" ", ""), rgb(facts.tokens["--status-error"]), `${where}: error is not red`);
    if (mark.fill === "hollow") assert.equal(mark.background, "rgba(0, 0, 0, 0)", `${where}: a hollow mark is filled`);
    // Signed out is the accent's hollow ring: it needs the person and runs nothing.
    if (mark.label === facts.signedOutLabel)
      assert.deepEqual([mark.tone, mark.fill, mark.motion], ["attention", "hollow", "still"], `${where}: signed out is not a hollow accent ring`);
    assert.equal(mark.pulse !== "none", mark.motion === "pulse", `${where}: pulse does not follow the state`);
    if (mark.motion === "pulse") assert.equal(mark.fill, "half", `${where}: connecting is not half-filled`);
  }
  const required = phase.startsWith("team")
    ? ["live"]
    : ["live", "attention", "danger", "rest", "neutral"];
  for (const tone of required) assert.ok(tones.has(tone), `${phase}: no ${tone} mark on screen`);
  if (phase.startsWith("team"))
    assert.ok(marks.some((mark) => mark.summary && mark.tone === "live" && mark.motion === "still"),
      `${phase}: the working team's summary has no still green mark`);
}

await receipt("started", 480_000);
const windowId = appWindowId();
const images = [];
const reports = {};
const artifacts = process.env.DURE_QA_ARTIFACT_ROOT ?? "artifacts/qa";
const imageDir = join(artifacts, `agent-status-marks-${proof}`);
mkdirSync(imageDir, { recursive: true });
const capture = (name) => {
  captureAppWindow(windowId, join(evidence, name));
  copyFileSync(join(evidence, name), join(imageDir, name));
  images.push(name);
};
for (const phase of PHASES) {
  reports[phase] = await receipt(phase);
  // An off-screen WKWebView window composites after the DOM settles.
  await delay(1_000);
  if (phase.startsWith("motion")) {
    for (let frame = 0; frame < MOTION_FRAMES; frame += 1) {
      capture(`${phase}-${String(frame).padStart(2, "0")}.png`);
      await delay(280);
    }
  } else {
    capture(`${phase}.png`);
  }
  writeFileSync(join(home, `agent-status-captured-${phase}`), "");
}
await receipt("done");

const failures = [];
for (const phase of PHASES) {
  try {
    assert.equal(reports[phase].dark, phase.endsWith("dark"), `${phase}: wrong theme`);
    verifyMarks(phase, reports[phase]);
    const facts = reports[phase];
    if (!phase.startsWith("team")) {
      assert.ok(facts.marks.some((mark) => mark.label === facts.signedOutLabel), `${phase}: no signed-out mark`);
      // Sign-outs account recovery is moving start again on another
      // account: they read as connecting, not as a wait for the person.
      for (const agentId of facts.moving) {
        const mark = facts.marks.find((entry) => entry.row === agentId);
        assert.ok(mark, `${phase}: ${agentId} has no mark`);
        assert.deepEqual([mark.label, mark.tone, mark.fill, mark.motion],
          [facts.connectingLabel, "neutral", "half", "pulse"], `${phase}: ${agentId} recovery is moving does not read as connecting`);
        // Its row says why, in its muted meta line.
        assert.ok(facts.rows[agentId]?.includes(facts.switchingLabel), `${phase}: ${agentId}'s row does not say it is switching account`);
      }
      assert.ok(!facts.rows[facts.signedOutAgent]?.includes(facts.switchingLabel), `${phase}: a sign-out recovery is not moving says it is switching account`);
    }
    // Its detail calls nobody: no sign-in guidance in the composer's place.
    if (phase.startsWith("recovery-moving")) {
      assert.equal(facts.detail.held, null, `${phase}: the detail asks the person to sign in`);
      assert.ok(!facts.detail.text?.includes(facts.signedOutLabel), `${phase}: the detail says signed out`);
      assert.ok(facts.detail.text?.includes(facts.switchingLabel), `${phase}: the detail does not say it is switching account`);
    }
    // The way out: the selected signed-out agent's detail names the state
    // and offers what opens its session, where the person signs in.
    if (phase.startsWith("signed-out")) {
      assert.ok(facts.detail.text?.includes(facts.signedOutLabel), `${phase}: the detail does not say signed out`);
      assert.ok(facts.detail.actions.length > 0, `${phase}: the detail offers no action`);
      assert.equal(facts.detail.held, facts.detail.heldExpected, `${phase}: no guidance where the composer would be`);
      assert.ok(facts.detail.actions.includes(facts.detail.accountLabel), `${phase}: no account switch beside Show in Space`);
    }
  } catch (error) {
    failures.push(error.message);
  }
}
const report = { result: failures.length === 0 ? "passed" : "failed", failures, images, reports };
writeFileSync(join(evidence, "agent-status-marks.json"), JSON.stringify(report, null, 2));
writeFileSync(join(imageDir, "agent-status-marks.json"), JSON.stringify(report, null, 2));
assert.deepEqual(failures, [], JSON.stringify(failures));
console.log("PASS: in the Work view working agents read green and breathe in step, a working team's summary is a still green mark, needs-you takes the accent and error red, sign-outs recovery is moving read as connecting, in light and dark", { imageDir });
