/**
 * What the person decided for a project, as `dure notify` meets it (#2846):
 * the person keeps an answer as decided for every agent of the project,
 * and a question asked in that project waits until its agent has read the
 * decisions. This host's backend keeps them and holds the question; it
 * holds one only when the request says which decisions the agent read, so
 * this command says so only to a backend that keeps them. A fault here
 * never holds a question: it goes out as before.
 */

import { TEAM_CAPABILITY } from "./channel-command.mjs";

/** What a backend that keeps decisions lists in `team.status`
 *  (`CONVERSATIONS_DECISIONS` in crates/dure-app/team/src/host/feature.rs). */
const DECISIONS_FEATURE = "conversations.decisions.v1";
/** How long asking the backend what it keeps may take, before the question
 *  goes out as before. */
const STATUS_DEADLINE_MS = 3_000;
/** A word a shell reads as it is. */
const PLAIN_WORD = /^[A-Za-z0-9_@%+=:,./-]+$/u;

export const DECISIONS_HELP = `--permission marks a question that asks leave: to spend money, delete,
publish, give access or sign in. The person answers it each time, with
--option or --field, or without them in their own words.

The person can keep an answer to a question as decided for its project, for
every agent there ("Do it this way from now on"). A question in a project with
decisions you have not read is not sent: it exits 3 and prints them, with the
command that sends it anyway (--decisions-read N added). If one of them answers
your question, go on as decided and say so instead of asking. A decision is
never a permission: a question with --permission always goes out.`;

/** The newest decision `--decisions-read` says the agent read: `{ read }`,
 *  `{}` without it, or `{ usage }`. */
export function decisionsReadFrom(values, ask) {
  const given = values["decisions-read"];
  if (given === undefined) return {};
  if (!/^(0|[1-9][0-9]*)$/u.test(given) || !Number.isSafeInteger(Number(given))) {
    return { usage: "--decisions-read takes the number a held question printed." };
  }
  if (!ask) return { usage: "--decisions-read goes with a question: --option, --field or --permission." };
  return { read: Number(given) };
}

/** Whether this host's backend keeps decisions, as its `team.status` says.
 *  Anything else, an error too, is no: the question goes out as before. */
export async function decisionsOffered({ backend, requestBackend }) {
  if (!backend?.profile?.expected?.capabilities?.includes(TEAM_CAPABILITY)) return false;
  try {
    const status = await requestBackend(backend.profile, {
      operation: "team.status",
      body: { schemaVersion: 1 },
      requiredCapabilities: [TEAM_CAPABILITY],
    }, { ...backend.transportOptions, deadlineMs: STATUS_DEADLINE_MS });
    const features = status?.result?.personal?.features;
    return Array.isArray(features) && features.includes(DECISIONS_FEATURE);
  } catch {
    return false;
  }
}

/** One word of a command, as the agent's shell reads it back. */
function shellWord(word, platform) {
  if (PLAIN_WORD.test(word)) return word;
  return platform === "win32"
    ? `'${word.replaceAll("'", "''")}'`
    : `'${word.replaceAll("'", "'\\''")}'`;
}

/** The agent's own `dure notify` arguments, `args`, as one command that
 *  says it read the decisions up to `newest`: in front of the rest, and in
 *  the place of a `--decisions-read` it gave. */
export function sendAnywayCommand(args, newest, platform = process.platform) {
  const kept = [];
  for (let at = 0; at < args.length; at += 1) {
    if (args[at] === "--") {
      kept.push(...args.slice(at));
      break;
    }
    if (args[at] === "--decisions-read") at += 1;
    else if (!args[at].startsWith("--decisions-read=")) kept.push(args[at]);
  }
  const words = ["dure", "notify", "--decisions-read", String(newest), ...kept];
  return words.map((word) => shellWord(word, platform)).join(" ");
}

/** A day as the agent tells the person of it: "Dec 20, 2026". */
function day(ms) {
  return new Date(ms).toLocaleDateString("en-US", { month: "short", day: "numeric", year: "numeric" });
}

/** What a held question says: what to do first, the command that sends it
 *  anyway, then each decision kept since the one the agent read. */
export function heldWords(receipt, command) {
  const { held, agent } = receipt;
  const project = agent?.project ?? "this project";
  const decisions = held.decisions ?? [];
  const newest = decisions.at(-1);
  const example = newest ? ` ("As you decided on ${day(newest.decidedAtMs)}: ${newest.answer}.")` : "";
  return [
    `Read what the person decided for ${project} before you ask: your question was not sent. `
      + "If one of these answers it, go on as decided, and say so where you would have asked"
      + `${example}. A decision is never a permission: ask leave with --permission. `
      + "If none answers it, send it anyway:",
    "",
    `  ${command}`,
    "",
    held.since > 0 ? `Decided for ${project} since ${held.since}:` : `Decided for ${project}:`,
    ...decisions.map((decision) =>
      `${decision.number}. ${day(decision.decidedAtMs)}: ${decision.question}\n   ${decision.answer}`),
  ].join("\n");
}
