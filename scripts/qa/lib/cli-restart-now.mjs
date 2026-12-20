import assert from "node:assert/strict";

/** Restart a running Agent now, stopping its current step, by the commands a
 * CLI recovery preview offers beside the restart between turns: Hmux's
 * restart, then the publication that names its new session. `continuation`
 * is that preview's; `json(...args)` runs `dure <args> --json` and parses its
 * output. Returns the publication's report. */
export function restartNow(continuation, json) {
  const steps = continuation?.restartNow;
  assert.ok(steps, `the preview offers a restart now: ${JSON.stringify(continuation).slice(0, 2000)}`);
  const run = (args) => json(...args.filter((arg) => arg !== "--json"));
  run(steps.start);
  return run(steps.publish);
}
