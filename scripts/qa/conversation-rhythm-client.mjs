import assert from "node:assert/strict";
import { copyFileSync, mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { appWindowId, captureAppWindow } from "./lib/app-window-capture.mjs";
import { waitForQaLogReceipt } from "./lib/qa-log-receipt.mjs";

const proof = process.env.DURE_QA_CONVERSATION_RHYTHM_PROOF;
const stage = process.env.DURE_QA_CONVERSATION_RHYTHM_STAGE ?? "after";
const evidence = process.env.DURE_QA_EVIDENCE_DIR;
const stateRoot = process.env.DURE_QA_STATE_ROOT;
const home = process.env.HOME;
assert.ok(proof && evidence && stateRoot && home, "Run through conversation-rhythm-smoke.sh");
assert.ok(home.startsWith(`${stateRoot}/`), "QA HOME must stay inside its state root");

const PHASES = [
  "work-few-light", "work-few-dark", "work-many-light", "work-many-dark",
  "chat-light", "chat-dark", "chat-copy-light", "chat-copy-dark",
];
/** The turn separation (`--spacing-chat-turn`), and the space between rows
 * of one turn (0.5rem, 0.625rem in a wide transcript). */
const TURN_SEPARATION = 24;
const ROW_GAP_MAX = 10;

function receipt(phase, timeoutMs = 240_000) {
  return waitForQaLogReceipt(`conversation-rhythm-${phase}`, proof, {
    timeoutMs, failedName: "conversation-rhythm-failed",
  });
}

/** The timeline places rows at measured heights it rounds to whole pixels,
 * so a space between two rows can be off by half a pixel either way. */
const near = (value, target, slack = 1) => Math.abs(value - target) <= slack;

/** Turns are one separation apart on every surface: a footer with only its
 * copy action overlays that space, and one with words (how long the turn
 * worked, how it ended) stands in it as a row. Rows of a turn sit closer
 * than turns. A shown copy action moves nothing, takes keyboard focus, and
 * stays between the turn's last row and the next prompt. */
function verify(phase, facts) {
  assert.equal(facts.turnToken, TURN_SEPARATION, `${phase}: the turn separation is ${facts.turnToken}px`);
  const turns = facts.spaces.filter(({ kind }) => kind === "turn");
  assert.ok(turns.length > 0, `${phase}: no two turns are in view`);
  for (const { kind, space, footerWords } of facts.spaces) {
    if (kind === "row") {
      assert.ok(space <= ROW_GAP_MAX + 1, `${phase}: rows of a turn are ${space}px apart`);
    } else if (footerWords) {
      assert.ok(space > TURN_SEPARATION, `${phase}: a footer with words takes no row (${space}px)`);
    } else {
      assert.ok(near(space, TURN_SEPARATION), `${phase}: two turns are ${space}px apart`);
    }
  }
  for (const footer of facts.copyActions) {
    assert.equal(footer.position, footer.words ? "static" : "absolute",
      `${phase}: a footer (${footer.words || "copy only"}) is ${footer.position}`);
    if (footer.copy) {
      assert.ok(footer.copy.height <= TURN_SEPARATION, `${phase}: the copy action is ${footer.copy.height}px tall`);
      assert.ok(footer.copy.tabIndex >= 0, `${phase}: the copy action takes no keyboard focus`);
    }
  }
  if (phase.startsWith("work")) {
    assert.ok(facts.copyActions.every(({ words }) => !words), `${phase}: an ended conversation's footer has words`);
  }
  if (phase === "chat-light" || phase === "chat-dark") {
    assert.ok(facts.copyActions.some(({ words }) => words === "Worked for 2m 05s"),
      `${phase}: the turn that worked past a minute does not say so`);
  }
  if (phase.startsWith("chat-copy")) {
    const { reveal } = facts;
    assert.equal(reveal.moved, false, `${phase}: showing the copy action moved the transcript`);
    assert.equal(reveal.focused, true, `${phase}: the copy action did not take focus`);
    assert.ok(reveal.lastRowBottom !== null && reveal.copy.top >= reveal.lastRowBottom - 0.5,
      `${phase}: the copy action covers the turn's last row (${JSON.stringify(reveal)})`);
    assert.ok(reveal.nextPromptTop !== null && reveal.copy.bottom <= reveal.nextPromptTop + 0.5,
      `${phase}: the copy action covers the next prompt (${JSON.stringify(reveal)})`);
  }
}

await receipt("started", 480_000);
const windowId = appWindowId();
const reports = {};
const images = [];
const artifacts = process.env.DURE_QA_ARTIFACT_ROOT ?? "artifacts/qa";
const imageDir = join(artifacts, `conversation-rhythm-${stage}-${proof}`);
mkdirSync(imageDir, { recursive: true });
for (const phase of PHASES) {
  reports[phase] = await receipt(phase);
  const name = `${stage}-${phase}.png`;
  // An off-screen WKWebView window composites after the DOM settles.
  await delay(1_000);
  captureAppWindow(windowId, join(evidence, name));
  copyFileSync(join(evidence, name), join(imageDir, name));
  images.push(name);
  writeFileSync(join(home, `conversation-rhythm-captured-${phase}`), "");
}
await receipt("done");

const failures = [];
for (const phase of PHASES) {
  try {
    assert.equal(reports[phase].dark, phase.endsWith("-dark"), `${phase}: wrong theme`);
    if (stage !== "before") verify(phase, reports[phase]);
  } catch (error) {
    failures.push(error.message);
  }
}
/** The spaces each phase measured, for the comparison of two stages. */
const spaces = Object.fromEntries(PHASES.map((phase) => {
  const of = (kind) => reports[phase].spaces.filter((space) => space.kind === kind).map(({ space }) => space);
  return [phase, { turn: of("turn"), row: of("row") }];
}));
const report = { stage, result: failures.length === 0 ? "passed" : "failed", failures, spaces, images, reports };
writeFileSync(join(evidence, "conversation-rhythm.json"), JSON.stringify(report, null, 2));
writeFileSync(join(imageDir, "conversation-rhythm.json"), JSON.stringify(report, null, 2));
assert.deepEqual(failures, [], JSON.stringify(failures));
console.log(`PASS: Conversation rhythm (${stage}) in light and dark`, { imageDir, spaces });
