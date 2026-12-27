/**
 * `dure notify --replaces SEQ --file PATH` (#4573): an agent sends its person
 * a file again, and the message says which earlier one it replaces. This
 * host's backend keeps both and folds the earlier one under the newest; this
 * checks the options, and says what it answered.
 */
import { backendRefusalCode } from "./backend-transport-error.mjs";
import { dureCommandLine } from "./dure-command-line.mjs";
import { workspaceOffers } from "./workspace-features.mjs";

/** What a backend that folds earlier versions lists in `team.status`
 *  (`MESSAGES_REPLACE` in crates/dure-app/team/src/host/feature.rs). */
const REPLACE_FEATURE = "messages.replace.v1";

export const REPLACES_HELP = `--replaces SEQ says that the files are a newer version of the ones you sent in
message SEQ: dure notify --replaces SEQ --file PATH -- "what changed". The
person sees the newest version, with the earlier ones folded under it. The
receipt names the number of each message that carries files. The new version
takes the place of the newest one, whichever version you name, and it alerts
only when the person wrote after the version it replaces.`;

const NOT_WITH = ["option", "many", "field", "permission", "otherwise", "by", "in", "decisions-read", "progress"];

/** The message `--replaces` names: `{ replaces }`, `{}` without it, or `{ usage }`. */
export function replacesFrom(values) {
  const given = values.replaces;
  if (given === undefined) return {};
  if (!/^[1-9][0-9]*$/u.test(given) || !Number.isSafeInteger(Number(given))) {
    return { usage: "--replaces takes the number of the message with the earlier version, as its receipt gave it." };
  }
  if (!values.file) return { usage: "--replaces goes with --file: it sends a newer version of a file." };
  const other = NOT_WITH.find((name) => values[name] !== undefined);
  if (other) return { usage: `--replaces cannot be combined with --${other}: it sends a newer version of a file, and asks nothing.` };
  return { replaces: Number(given) };
}

/** Why a newer version can't go to this host's backend, `{ code, message }`,
 *  or null: asked before any file is sent. */
export async function replacingProblem(context) {
  try {
    if (await workspaceOffers(REPLACE_FEATURE, context)) return null;
  } catch (error) {
    const code = backendRefusalCode(error) ?? error?.code ?? "backend_transport_failed";
    return { code, message: `This host's Dure backend did not say whether it takes --replaces (${code}). Nothing was sent.` };
  }
  return {
    code: "notify_replaces_unsupported",
    message: "This host's Dure backend does not take --replaces yet, so nothing was sent: update Dure on this host, or send the file without it.",
  };
}

/** Why the message named can't be replaced, by the reason the host gives. */
const NOT_REPLACED = Object.freeze({
  not_own: "that message is not one of your own.",
  a_question: "that message asks a question: withdraw it with dure notify --withdraw SEQ, and ask again.",
  carries_no_file: "that message carries no file.",
  a_response: "that message is your final response, which stays as it is.",
});

/** Why the host did not take the newer version, in one sentence; none for a refusal of anything else. */
export function notReplacedWords(refusal, replaces) {
  if (replaces !== undefined && refusal?.refused === "unknown_message") {
    return `there is no message ${replaces} in your conversation with the person.`;
  }
  if (refusal?.refused !== "invalid_replacement") return undefined;
  return NOT_REPLACED[refusal.why] ?? `Dure did not take it as a newer version (${refusal.why}).`;
}

/** What a receipt says of a message with files, `kept`: its number, what it
 *  replaced, and, of a file sent before under the same name, the command that
 *  replaces that one next time. */
export function versionLines(kept, files) {
  if (!Number.isSafeInteger(kept?.seq) || files.length === 0) return [];
  if (Number.isSafeInteger(kept.replaced)) {
    return [`This is message ${kept.seq}; it replaces message ${kept.replaced}, which is folded under it.`];
  }
  const lines = [`This is message ${kept.seq}.`];
  const same = kept.sameName;
  if (Number.isSafeInteger(same?.seq) && typeof same.name === "string") {
    const command = dureCommandLine(["notify", "--replaces", String(kept.seq), ...files.flatMap((path) => ["--file", path])]);
    lines.push(`You sent ${same.name} before, in message ${same.seq}. If the next one is a newer version of it: ${command} -- "what changed"`);
  }
  return lines;
}
