import { PROVIDERS } from "./contracts/provider-catalog.mjs";
import { parseSlashCommandDraft } from "./contracts/slash-command.mjs";
import { SendFailure, sendTargetUnavailable } from "./send-failure.mjs";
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

/** The provider whose prompt `session` shows: the agent the Host sees in it,
 * which can be one started by hand in a shell, or else what it was started as. */
export const promptProvider = (session) => session?.runtime?.agentIdentity?.agent ?? session?.provider?.id;

/** Why the terminal `session` (as `dure inspect` reads it) does not run
 * `command` now, or undefined when it may, also when what its agent does is
 * not known. Background work left by an ended turn leaves the prompt free.
 * `waitFor(sessionId)` is the command that waits for the turn. */
export function terminalCommandRefusal(command, session, waitFor) {
  const provider = promptProvider(session);
  if (!session || TAKE_COMMANDS_ANYWHERE.has(provider)) return undefined;
  const state = sessionAgentState(session);
  if (state?.lifecycle !== "running" || state.activity !== "working" || state.backgroundWork) return undefined;
  const target = shortId(session.sessionId);
  return refusal(`Session ${target} is in a turn, during which ${provider} may drop /${command}. ` +
    `Send it again when the turn ends: ${waitFor(target)}.`);
}

/** The commands a terminal prompt of `providerId` runs (`terminalCommand` in
 * the provider catalog), or undefined when that was not measured. */
const commandForm = (providerId) =>
  Object.hasOwn(PROVIDERS, providerId ?? "") ? PROVIDERS[providerId].terminalCommand : undefined;

const COMMAND_FORMS = Object.values(PROVIDERS).flatMap((spec) => spec.terminalCommand ?? []);

/** `text` as a terminal prompt with this command form counts it, and whether
 * it is more than that prompt runs as a command. */
function measure(text, { maxCharacters, maxLines = Infinity, tabCharacters = 1, countsCodePoints = false }) {
  const drawn = text.replaceAll("\t", " ".repeat(tabCharacters));
  const characters = countsCodePoints ? [...drawn].length : drawn.length;
  const lines = text.split(/\r\n|\r|\n/u).length;
  return { characters, lines, tooLong: characters > maxCharacters || lines > maxLines };
}

const fitsEveryTerminal = (text) => !COMMAND_FORMS.some((form) => measure(text, form).tooLong);

/** Whether every terminal whose commands are known runs `text`, so that its
 * provider need not be known. */
export function commandRunsInEveryTerminal(text) {
  const { name, args } = parseSlashCommandDraft(text);
  return fitsEveryTerminal(text) && !(args && COMMAND_FORMS.some((form) => form.withoutText?.includes(name)));
}

const count = (number, noun) => `${number} ${noun}${number === 1 ? "" : "s"}`;
const commandLimit = ({ maxCharacters, maxLines }) =>
  `up to ${count(maxCharacters, "character")}${maxLines ? ` on up to ${count(maxLines, "line")}` : ""}`;
const SHORTEN = "Shorten it, or send the details first as a message and then a short command.";

/** Why the terminal prompt of a `providerId` agent reads the provider command
 * `text` as a message whenever it is sent, or undefined when it runs it or
 * that was not measured. The Host writes input as one bracketed paste, which
 * a prompt takes as pasted text from some length on (#4434). */
export function terminalCommandTextRefusal(text, providerId) {
  const { name, args } = parseSlashCommandDraft(text);
  if (providerId === undefined) {
    if (fitsEveryTerminal(text)) return undefined;
    const least = COMMAND_FORMS.reduce((a, b) => (b.maxCharacters < a.maxCharacters ? b : a));
    return refusal(`Dure could not read which provider runs there, and some read a /${name} this long as pasted text, ` +
      `not run it. Send it again, or keep it to ${commandLimit(least)}.`);
  }
  const form = commandForm(providerId);
  if (!form) return undefined;
  const { label } = PROVIDERS[providerId];
  if (args && form.withoutText?.includes(name)) {
    return refusal(`${label} takes no text after /${name} and would read the line as a message, not run it. Send /${name} alone.`);
  }
  const { characters, lines, tooLong } = measure(text, form);
  if (!tooLong) return undefined;
  return new SendFailure("dure_send_command_too_long",
    `${label} would read this /${name} as pasted text, not run it: it has ${count(characters, "character")} on ` +
    `${count(lines, "line")}, and a command runs there with ${commandLimit(form)}. ${SHORTEN} Nothing was sent.`);
}
