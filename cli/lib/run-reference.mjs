import { switchAccountArgs } from "./run-account-target.mjs";
import { dureCommandLine, quoteArgument } from "./dure-command-line.mjs";
import { CONVERSATION_WRITER_REASONS, isConversationAgent } from "./contracts/conversation-writer-reasons.mjs";
import { isDureDomainIdV1 } from "./contracts/protocol-identity.mjs";
import { nameOrShortId, shortId } from "./short-id.mjs";

const whole = (id) => id;

/** The public fields of an Agent named by the backend, including one that
 * continues another Agent's conversation. A name alone cannot select it. */
export function namedAgent(value) {
  if (!isDureDomainIdV1(value?.agentId)) return undefined;
  const { agentId, name } = value;
  return { agentId, name: isConversationAgent(value) ? name : agentId };
}

export const holderLabel = ({ agentId, name }) => name === agentId ? agentId : `${name} [${agentId}]`;

export const supersededMessage = (holder) =>
  `This run is superseded. Agent ${holderLabel(holder)} now runs this conversation.`;

export const continuedMessage = (agent) => `This conversation continued in ${holderLabel(agent)}.`;

export const openHolder = (holder, { backendId }) =>
  `Open: ${runCommandLine({ selector: holder.agentId, backendId }, "open")} --space <space-id>`;

export const formatSupersededRefusal = (report, reference) =>
  withAgentId([`${reference.name}: ${report.error.message}`, openHolder(report.supersededBy, reference)], reference).join("\n");

export function supersededRefusal(observation) {
  const supersededBy = observation.state === "stable" ? namedAgent(observation.supersededBy) : undefined;
  return supersededBy && { ok: false, state: "refused", supersededBy,
    // Refusal harm (repeat): resuming or switching a superseded run record starts a second live agent on the same provider conversation.
    error: { code: "conversation_session_running", message: supersededMessage(supersededBy) } };
}

/**
 * How `dure runs` text names the Agent a command selected. Reports keep exact
 * IDs for --json; text leads with `name` and prints commands that take
 * `selector`, which selects the same Agent again: its name in the app's Agent
 * list, or what the person typed when the list does not hold it, because an
 * earlier Run's name may belong to another Agent now. A name somebody gave
 * the Agent on its backend (`givenName`) comes first. An Agent known only by
 * the ID of its Run record is named by its short ID (short-id.mjs), which
 * selects it too.
 */
export function runReference(report) {
  const owner = report.run ?? report.agent ?? report.projectMove ?? {};
  // Only a Run record is sure to select its Agent by the beginning of its ID.
  const show = report.run ? shortId : whole;
  return {
    agentId: owner.agentId,
    name: owner.givenName ?? nameOrShortId(owner.selector ?? owner.name ?? report.selector, owner.agentId, show),
    selector: nameOrShortId(owner.selector ?? report.selector, owner.agentId, show),
    backendId: report.backendProfileId,
    show,
  };
}

/** A `dure runs` command for this Agent, on the backend the person chose. */
export const runCommandLine = ({ selector, backendId }, action, ...options) =>
  dureCommandLine(["runs", action, selector, ...options, ...(backendId ? ["--backend", backendId] : [])]);

/** A backend's text as a sentence, for words that follow it. */
export const sentence = (text) => (/[.!?]$/.test(text) ? text : `${text}.`);

/** Only replace references to the selected Agent. A writer conflict
 * names the other Agent, whose name could itself contain the selected ID. */
export function namedMessage(error, { agentId, selector }, fallback) {
  const message = error.message ?? fallback;
  return agentId && !CONVERSATION_WRITER_REASONS.includes(error.remoteCode ?? error.code)
    ? message.replaceAll(agentId, quoteArgument(selector)) : message;
}

/** Whether `line` carries `agentId`: whole, or as `show` gives it as one
 * word of a command, since a Session line shows the same short ID. */
const carries = (line, agentId, show) => line.includes(agentId) ||
  (line.includes("dure ") && line.split(/\s+/u).includes(show(agentId)));

/** Lines about one Agent, ending with its ID as the reference's `show` gives
 * it, whole by default, unless an exact command among them already carries
 * it, whole or short. */
export const withAgentId = (lines, { agentId, show = whole }) =>
  !agentId || lines.some((line) => carries(line, agentId, show)) ? lines
    : [...lines, `ID: ${show(agentId)}`];

/** Retry the same action with one exact Agent ID. Execution flags are left
 * out so the retry previews first and returns its own exact Apply command. */
export function exactRunRetry({ action, agentId, opts, backendId }) {
  return ["runs", action, agentId,
    ...(["notify", "recovery", "keep-awake", "follow-pr", "follow-checks", "lifecycle", "rename"].includes(action) ? opts.rest.slice(2) : []),
    ...(action === "switch-account" ? switchAccountArgs(opts.account, opts.anyway) : []),
    ...(action === "open" ? ["--space", opts.space] : []),
    ...(opts.permissionOverride === undefined ? [] : ["--permission-override", opts.permissionOverride]),
    ...(action === "move" ? ["--project", opts.project] : []),
    "--backend", backendId];
}
