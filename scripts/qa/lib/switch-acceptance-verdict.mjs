// The verdict of one account-switch acceptance case (#2675), from what the
// driver observed. A case passes only on what the agent did: it finished its
// task on the new account with the job's result, read the message once, was
// given its task once and kept its manager and child. A switch that reports
// success is not enough. Pure, so the rules have tests of their own.

/** How long Dure may take to say why it does not switch. */
export const SAY_WHY_WITHIN_SECONDS = 300;

const oneLine = (text, limit = 280) => {
  const line = String(text ?? "").replace(/\s+/gu, " ").trim();
  return line.length > limit ? `${line.slice(0, limit - 1)}…` : line;
};

/** Whether `said` can be a sentence a person acts on, not a bare code:
 * words that start with a letter, several of them, and not one snake_case
 * token. The CLI's own words for a code without a next step (`bare`) never
 * are: they name the code, not the cause. */
export function saysWhy(said, { bare = false } = {}) {
  if (bare) return false;
  const line = oneLine(said, Infinity);
  const words = line.split(" ").filter((word) => /^[A-Za-z]/u.test(word) && !/^[a-z0-9]+(?:_[a-z0-9]+)+[:.]?$/u.test(word));
  return words.length >= 6;
}

const quote = (said) => (said ? ` Dure said: "${oneLine(said)}"` : " Dure said nothing.");

/** What went wrong besides where the task finished, in order. */
function defects({ reads, links }) {
  const found = [];
  if (reads.message !== 1) found.push(reads.message === 0 ? "the message was never read" : `the message was read ${reads.message} times`);
  if (reads.task !== 1) found.push(`the task was given ${reads.task} times`);
  if (!links.managerKept) found.push(`its manager changed (${links.manager ?? "none"})`);
  if (!links.childKept) found.push(`its child left it (${links.childManager ?? "no manager"})`);
  return found;
}

const lastStep = (steps) => {
  const step = steps.at(-1);
  return step ? `${step.kind} on ${step.account}` : "none";
};

/**
 * `observation`:
 * - `accounts`: `{ from, to }`, the logins the agent starts on and moves to.
 * - `stopped`: `{ stage, said }` when the case stopped before the switch could
 *   be judged (setup, start, task or message), else null.
 * - `switch`: `{ state, seconds, said, bare }`; state is switched, refused,
 *   timed_out (the command's own --timeout) or waiting (still waiting when
 *   the case's time ran out). `said` is the last thing the command printed;
 *   `bare` when that is only the CLI's generic words for an error code.
 * - `finalAccount`: the login the agent's runtime has at the end.
 * - `done`: `{ account }` of the model request that finished the task, or null.
 * - `steps`: the agent's model requests, `{ kind, account }`, oldest first.
 * - `reads`: `{ message, task }`, how often each reached the agent.
 * - `links`: `{ managerKept, childKept, manager, childManager }`.
 *
 * Returns `{ outcome, detail }`; outcome is passed, not_switched (Dure
 * refused, said why in time, and the agent finished where it was), question
 * (it finished, but on the old account, because the switch waited for its
 * work) or failed. The agent's job ends long before the switch's own
 * timeout, so a switch that timed out waited for nothing: failed.
 */
export function verdict(observation) {
  const { accounts, stopped, done, steps } = observation;
  if (stopped) return { outcome: "failed", detail: `stopped at ${stopped.stage}.${quote(stopped.said)}` };
  const move = observation.switch;
  const found = defects(observation);
  const finished = done ? `finished on ${done.account}` : `never finished (last step: ${lastStep(steps)})`;
  if (move.state === "waiting") {
    return { outcome: "failed", detail: `the switch was still waiting after ${move.seconds} s; the agent ${finished}.${quote(move.said)}` };
  }
  if (move.state === "timed_out") {
    return { outcome: "failed", detail: `the switch gave up after its own ${move.seconds} s; the agent ${finished}.${quote(move.said)}` };
  }
  if (move.state !== "switched") {
    const why = `not switched (${move.state} after ${move.seconds} s)`;
    if (!saysWhy(move.said, move)) return { outcome: "failed", detail: `${why} without a reason a person can act on.${quote(move.said)}` };
    if (move.seconds > SAY_WHY_WITHIN_SECONDS) return { outcome: "failed", detail: `${why}: the reason came too late.${quote(move.said)}` };
    if (done?.account !== accounts.from || found.length > 0) {
      return { outcome: "failed", detail: `${why}; the agent ${finished}${found.length ? `; ${found.join("; ")}` : ""}.${quote(move.said)}` };
    }
    return { outcome: "not_switched", detail: `${why}; the agent finished on ${accounts.from}.${quote(move.said)}` };
  }
  if (observation.finalAccount !== accounts.to) {
    return { outcome: "failed", detail: `the switch reported done after ${move.seconds} s, but the agent runs on ${observation.finalAccount ?? "no account"}.${quote(move.said)}` };
  }
  if (!done) return { outcome: "failed", detail: `switched in ${move.seconds} s, then the agent ${finished}.` };
  if (found.length > 0) return { outcome: "failed", detail: `switched in ${move.seconds} s and ${finished}, but ${found.join("; ")}.` };
  if (done.account !== accounts.to) {
    return { outcome: "question", detail: `finished on ${done.account} before the switch, which waited ${move.seconds} s for its work; then switched to ${accounts.to}.` };
  }
  return { outcome: "passed", detail: `switched in ${move.seconds} s and finished on ${accounts.to}: the job's result used, the message read once, manager and child kept.` };
}

/** One line of the table: the case, its outcome and why. */
export function verdictLine(name, { outcome, detail }) {
  return `${name.padEnd(16)} ${outcome.toUpperCase().replace("_", " ").padEnd(13)} ${detail}`;
}
