import assert from "node:assert/strict";
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { captureProbePhases } from "./lib/probe-phase-capture.mjs";

const proof = process.env.DURE_QA_CHAT_TURN_FAILURE_PROOF;
const evidence = process.env.DURE_QA_EVIDENCE_DIR;
const stateRoot = process.env.DURE_QA_STATE_ROOT;
const home = process.env.HOME;
assert.ok(proof && evidence && stateRoot && home, "Run through chat-turn-failure-smoke.sh");
assert.ok(home.startsWith(`${stateRoot}/`), "QA HOME must stay inside its state root");

const STATES = ["refused", "model-unavailable", "connection-lost", "overloaded", "signed-out", "no-cause"];
const PHASES = ["light", "dark"].flatMap((theme) => STATES.map((state) => `${state}-${theme}`));

/** What each failure must read: Dure's sentence, what sits beneath it, and
 * what the composer offers (null: nothing). */
function expectation(state, expected) {
  return {
    refused: { sentence: expected.refused, detail: expected.words, actions: [expected.chooseModel] },
    "model-unavailable": {
      sentence: expected.modelUnavailable,
      detail: `HTTP 404 · ${expected.words}`,
      actions: [expected.chooseModel],
    },
    "connection-lost": { sentence: expected.connectionLost, detail: expected.words, actions: null },
    overloaded: { sentence: expected.providerUnavailable, detail: expected.words, actions: null },
    "signed-out": {
      sentence: expected.authenticationFailed,
      detail: expected.words,
      actions: [expected.signIn, expected.manageAccounts],
    },
    "no-cause": { sentence: expected.providerError, detail: null, actions: null },
  }[state];
}

/** Dure's sentence leads in the danger colour; Claude's own words sit muted
 * and selectable beneath it, shown once; the composer offers only the
 * recoveries the cause justifies, under the same sentence. */
function verify(phase, facts) {
  const [state] = STATES.filter((name) => phase.startsWith(`${name}-`));
  const want = expectation(state, facts.expected);
  assert.equal(facts.dark, phase.endsWith("-dark"), `${phase}: wrong theme`);
  assert.equal(facts.sentence, want.sentence, `${phase}: wrong sentence`);
  assert.equal(facts.sentenceColor, facts.tokens.destructive, `${phase}: the sentence is not the danger colour`);
  assert.equal(facts.detail, want.detail, `${phase}: wrong words beneath the sentence`);
  if (want.detail !== null) {
    assert.notEqual(facts.detailColor, facts.tokens.destructive, `${phase}: Claude's words are not muted`);
    assert.equal(facts.detailSelectable, true, `${phase}: Claude's words cannot be selected`);
    assert.equal(facts.wordsShown, 1, `${phase}: Claude's words show more than once`);
  }
  if (want.actions === null) {
    assert.equal(facts.banner, null, `${phase}: the composer offers a recovery the cause does not justify`);
  } else {
    assert.deepEqual(facts.banner, { text: want.sentence, actions: want.actions }, `${phase}: wrong composer offer`);
  }
}

const artifacts = process.env.DURE_QA_ARTIFACT_ROOT ?? "artifacts/qa";
const imageDir = join(artifacts, `chat-turn-failure-${proof}`);
const { reports, images } = await captureProbePhases({
  prefix: "chat-turn-failure", proof, phases: PHASES, home, evidence, imageDir,
});

const failures = [];
for (const phase of PHASES) {
  try {
    verify(phase, reports[phase]);
  } catch (error) {
    failures.push(error.message);
  }
}
const report = { result: failures.length === 0 ? "passed" : "failed", failures, images, reports };
writeFileSync(join(evidence, "chat-turn-failure.json"), JSON.stringify(report, null, 2));
writeFileSync(join(imageDir, "chat-turn-failure.json"), JSON.stringify(report, null, 2));
assert.deepEqual(failures, [], JSON.stringify(failures));
console.log("PASS: each failed turn leads with Dure's sentence, Claude's own words muted beneath it, and only the recoveries its cause justifies, in light and dark", { imageDir });
