/**
 * What the person decided for a project, as `dure notify` meets it (#2846):
 * the person keeps an answer as decided for every agent of the project,
 * and a question asked in that project waits until its agent has read the
 * decisions. This host's backend keeps them and holds the question; it
 * holds one only when the request says which decisions the agent read, so
 * this command says so only to a backend that keeps them. A fault here
 * never holds a question: it goes out as before.
 */

import { dureCommandLine } from "./dure-command-line.mjs";
import { workspaceOffers } from "./workspace-features.mjs";

/** What a backend that keeps decisions lists in `team.status`
 *  (`CONVERSATIONS_DECISIONS` in crates/dure-app/team/src/host/feature.rs). */
const DECISIONS_FEATURE = "conversations.decisions.v1";

export const DECISIONS_HELP = `  --permission         Ask each time before spending, deleting, publishing,
                       granting access or signing in. Use --option or --field
                       without --otherwise. A decision never grants permission.
  --decisions-read N   Use the command printed on exit 3 if no saved project
                       decision answers the question. Otherwise follow the
                       decision and say so.
  Unread decisions for all agents in this project hold a question unless
  it carries --permission or --file.`;

/** The newest decision `--decisions-read` says the agent read: `{ read }`,
 *  `{}` without it, or `{ usage }`. */
export function decisionsReadFrom(values, ask) {
  const given = values["decisions-read"];
  if (given === undefined) return {};
  if (!/^(0|[1-9][0-9]*)$/u.test(given) || !Number.isSafeInteger(Number(given))) {
    return { usage: "--decisions-read takes the number a held question printed." };
  }
  if (!ask) return { usage: "--decisions-read goes with a question: --option or --field." };
  return { read: Number(given) };
}

/** Whether this host's backend keeps decisions, as its `team.status` says.
 *  Anything else, an error too, is no: the question goes out as before. */
export async function decisionsOffered(context) {
  try {
    return await workspaceOffers(DECISIONS_FEATURE, context);
  } catch {
    return false;
  }
}

/** The agent's own `dure notify` arguments, `args`, as one command that
 *  says it read the decisions up to `newest`: in front of the rest, and in
 *  the place of a `--decisions-read` it gave. */
export function sendAnywayCommand(args, newest) {
  const kept = [];
  for (let at = 0; at < args.length; at += 1) {
    if (args[at] === "--") {
      kept.push(...args.slice(at));
      break;
    }
    if (args[at] === "--decisions-read") at += 1;
    else if (!args[at].startsWith("--decisions-read=")) kept.push(args[at]);
  }
  return dureCommandLine(["notify", "--decisions-read", String(newest), ...kept]);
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
  const said = newest?.answer.replace(/[.!?]+$/u, "");
  const example = newest ? ` ("As you decided on ${day(newest.decidedAtMs)}: ${said}.")` : "";
  return [
    `Read what the person decided for ${project} before you ask: your question was not sent. `
      + "If one of these answers it, go on as decided, and say so where you would have asked"
      + `${example}. A decision is never a permission: ask leave with --permission. `
      + "If none answers it, send it anyway:",
    "",
    `  ${command}`,
    "",
    held.since > 0 ? `Decided for ${project} after decision ${held.since}:` : `Decided for ${project}:`,
    ...decisions.map((decision) =>
      `${decision.number}. ${day(decision.decidedAtMs)}: ${decision.question}\n   ${decision.answer}`),
  ].join("\n");
}
