import { parseSlashCommandDraft } from "./contracts/slash-command.mjs";
import { sendTargetUnavailable } from "./send-failure.mjs";
import { sessionAgentState } from "./session-runtime-projection.mjs";
import { shortId } from "./short-id.mjs";

// A provider command such as `/compact` runs only where its provider reads it
// as one. Anywhere else the agent would read it as a message, or its provider
// would drop it, while the sender holds a receipt: such a send is refused.

/** The name of the provider command `text` is, without its slash, or
 * undefined for a message. */
export const providerCommandName = (text) => parseSlashCommandDraft(text)?.name || undefined;

/** The providers that take a command wherever they take a message: Claude Code
 * runs one typed or steered into a running turn itself, at once or when the
 * turn ends, and runs it in a Chat too. The others run commands only at their
 * terminal's prompt, and may drop one typed during a turn (Codex: "'/compact'
 * is disabled while a task is in progress"). */
const TAKE_COMMANDS_ANYWHERE = new Set(["claude"]);

const refusal = (why) => sendTargetUnavailable(`${why} Nothing was sent.`);

/** Why a durable inbox takes no command. */
export const inboxCommandRefusal = (name, command) => refusal(
  `${name} would read /${command} as a message in its inbox, not run it: a provider command runs only in an agent's ` +
  "terminal or Chat.");

/** Why the Chat of a `providerId` agent does not run `text`, or undefined when
 * it does or `text` is a message. */
export function chatCommandRefusal(text, { agentId, providerId }) {
  const command = providerCommandName(text);
  if (!command || TAKE_COMMANDS_ANYWHERE.has(providerId)) return undefined;
  return refusal(`${agentId} runs in a ${providerId} Chat, which has no provider commands: the agent would read ` +
    `/${command} as a message, not run it.`);
}

/** Why the terminal `session` (as `dure inspect` reads it) does not run
 * `command` now, or undefined when it may, also when what its agent does is
 * not known. Background work left by an ended turn leaves the prompt free.
 * `waitFor(sessionId)` is the command that waits for the turn. */
export function terminalCommandRefusal(command, session, waitFor) {
  if (!session || TAKE_COMMANDS_ANYWHERE.has(session.provider.id)) return undefined;
  const state = sessionAgentState(session);
  if (state?.lifecycle !== "running" || state.activity !== "working" || state.backgroundWork) return undefined;
  const target = shortId(session.sessionId);
  return refusal(`Session ${target} is in a turn, during which ${session.provider.id} may drop /${command}. ` +
    `Send it again when the turn ends: ${waitFor(target)}.`);
}
