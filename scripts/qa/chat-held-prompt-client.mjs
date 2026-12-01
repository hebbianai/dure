import assert from "node:assert/strict";
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { captureProbePhases } from "./lib/probe-phase-capture.mjs";

const proof = process.env.DURE_QA_CHAT_HELD_PROMPT_PROOF;
const evidence = process.env.DURE_QA_EVIDENCE_DIR;
const stateRoot = process.env.DURE_QA_STATE_ROOT;
const home = process.env.HOME;
assert.ok(proof && evidence && stateRoot && home, "Run through chat-held-prompt-smoke.sh");
assert.ok(home.startsWith(`${stateRoot}/`), "QA HOME must stay inside its state root");

const SCENES = ["held-turn", "held-steers", "taken-up"];
const PHASES = ["light", "dark"].flatMap((theme) => SCENES.map((scene) => `${scene}-${theme}`));

/** A message Claude has not taken up wears the queued frame and caption in
 * place, quiet: a hairline, no fill, muted words, in one tone however early
 * it sits. Every other message reads
 * as sent. Nothing shimmers while the turn's own message waits; with steers
 * waiting, the running tool does, and "Responding…" returns once Claude took
 * the turn's message up. */
function verify(phase, facts) {
  const [scene] = SCENES.filter((name) => phase.startsWith(`${name}-`));
  const { expected, tokens } = facts;
  assert.equal(facts.dark, phase.endsWith("-dark"), `${phase}: wrong theme`);
  const frameOf = (text) => {
    const bubble = facts.bubbles.find((candidate) => candidate.text.endsWith(text));
    assert.ok(bubble, `${phase}: no bubble ends with ${JSON.stringify(text)}`);
    return bubble;
  };
  const held = {
    "held-turn": [expected.ask],
    "held-steers": expected.steers,
    "taken-up": [],
  }[scene];
  const sent = {
    "held-turn": [expected.askEarlier],
    "held-steers": [expected.askEarlier, expected.askTests],
    "taken-up": [expected.askEarlier, expected.ask],
  }[scene];
  for (const text of held) {
    const bubble = frameOf(text);
    assert.equal(bubble.frame, "queued", `${phase}: ${text} is not queued`);
    assert.ok(bubble.text.startsWith(expected.queued), `${phase}: ${text} does not say ${expected.queued}`);
    assert.equal(bubble.border, "1px", `${phase}: ${text} has no hairline`);
    assert.equal(bubble.background, "rgba(0, 0, 0, 0)", `${phase}: ${text} has a fill`);
    assert.equal(bubble.color, tokens.muted, `${phase}: ${text} is not muted`);
    assert.equal(bubble.wordsOpacity, "1", `${phase}: ${text} is quieter than the other held messages`);
  }
  for (const text of sent) assert.equal(frameOf(text).frame, "sent", `${phase}: ${text} is not sent`);
  assert.equal(facts.bubbles.length, held.length + sent.length, `${phase}: unexpected bubbles`);
  const shimmering = {
    "held-turn": [],
    "held-steers": ["Bash pnpm test"],
    "taken-up": [expected.responding],
  }[scene];
  assert.deepEqual(facts.shimmering, shimmering, `${phase}: wrong live line`);
}

const artifacts = process.env.DURE_QA_ARTIFACT_ROOT ?? "artifacts/qa";
const imageDir = join(artifacts, `chat-held-prompt-${proof}`);
const { reports, images } = await captureProbePhases({
  prefix: "chat-held-prompt", proof, phases: PHASES, home, evidence, imageDir,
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
writeFileSync(join(evidence, "chat-held-prompt.json"), JSON.stringify(report, null, 2));
writeFileSync(join(imageDir, "chat-held-prompt.json"), JSON.stringify(report, null, 2));
assert.deepEqual(failures, [], JSON.stringify(failures));
console.log("PASS: messages Claude has not taken up read as queued in place, and the running turn claims a response only once Claude took its own message up, in light and dark", { imageDir });
