import { dureCommandLine, quoteArgument } from "./dure-command-line.mjs";

/**
 * How `dure runs` text names the Agent a command selected. Reports keep exact
 * IDs for --json; text leads with `name` and prints commands that take
 * `selector`, which selects the same Agent again: its name in the app's Agent
 * list, or what the person typed when the list does not hold it, because an
 * earlier Run's name may belong to another Agent now. A name somebody gave
 * the Agent on its backend (`givenName`) comes first.
 */
export function runReference(report) {
  const owner = report.run ?? report.agent ?? report.projectMove ?? {};
  return {
    agentId: owner.agentId,
    name: owner.givenName ?? owner.selector ?? owner.name ?? report.selector,
    selector: owner.selector ?? report.selector,
    backendId: report.backendProfileId,
  };
}

/** A `dure runs` command for this Agent, on the backend the person chose. */
export const runCommandLine = ({ selector, backendId }, action, ...options) =>
  dureCommandLine(["runs", action, selector, ...options, ...(backendId ? ["--backend", backendId] : [])]);

/** A backend's text as a sentence, for words that follow it. */
export const sentence = (text) => (/[.!?]$/.test(text) ? text : `${text}.`);

/** An error for text. Messages are composed with the exact Agent ID. */
export const namedMessage = (message, { agentId, selector }) =>
  agentId ? message.replaceAll(agentId, quoteArgument(selector)) : message;

/** Lines about one Agent, ending with its ID unless an exact command among
 * them already carries it. */
export const withAgentId = (lines, { agentId }) =>
  !agentId || lines.some((line) => line.includes(agentId)) ? lines : [...lines, `ID: ${agentId}`];
