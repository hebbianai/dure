/** An account folder can hold entries of its own where Dure links the shared
 * ones from the provider's home, such as a `skills` folder made by hand. A
 * backend that can't prepare the folder for a launch then names them, in
 * provider-profile's `blocked_error` (#1319): as a start's refusal, and since
 * #2733 as the message of a switch's, which keeps the account registry's
 * code. The CLI and the desktop app read them here, so a start and a switch
 * say the same thing. A Rust test keeps these words equal to the backend's. */
const OWN = "the account folder has its own ";
const WHERE = " where Dure links the shared ones from the provider's home; move them out of the folder and try again";
const NAME = "[\\w.-]+";
const escaped = (text) => text.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
// One name, "a and b", "a, b and c", or "a, b and 3 more".
const OWN_ENTRIES = new RegExp(
  `\\b${escaped(OWN)}(${NAME}(?:, ${NAME})*(?: and (?:\\d+ more|${NAME}))?)${escaped(WHERE)}\\.?$`,
  "i",
);

/** The refusals that carry those words: a start's check, and the account
 * registry's refusal of the login a switch would launch on. */
const REFUSALS = new Set([
  "credential_overlay_wrong_type",
  "credential_overlay_wrong_target",
  "provider_credential_profile_unavailable",
]);

/** The entries `text` names, for a client to list in its own language: their
 * names, and how many more the backend left out. Undefined for any other
 * text: nothing else of it is shown. */
export function accountFolderEntries(text) {
  const listed = typeof text === "string" ? OWN_ENTRIES.exec(text)?.[1] : undefined;
  if (!listed) return undefined;
  const [, shown, last] = /^(.*?)(?: and (.+))?$/.exec(listed);
  const names = shown.split(", ");
  const more = /^(\d+) more$/.exec(last ?? "");
  return more ? { names, more: Number(more[1]) } : { names: last ? [...names, last] : names, more: 0 };
}

/** The CLI's sentence for the refusal `{ code, message }` of such a folder,
 * which is the backend's. Only the entries' names come from the message. */
export function accountFolderSentence({ code, message } = {}) {
  const listed = REFUSALS.has(code) && typeof message === "string" ? OWN_ENTRIES.exec(message)?.[1] : undefined;
  return listed && `The ${OWN.slice(4)}${listed}${WHERE}.`;
}

// Prompt delivery carries a sentence, without the structured details of
// preflight. Take only the login from that known sentence.
export function firstSetupLogin({ accountName, accountId, detail } = {}) {
  const name = typeof detail === "string"
    ? /^Antigravity's first setup is still open for (.{1,128})\. Answer its questions in the agent's terminal\./u.exec(detail)?.[1]
    : accountName;
  if (detail && name === "this account") return;
  return typeof name === "string" && name !== accountId && /^[^/\\@\p{Cc}]{1,128}$/u.test(name) ? name : undefined;
}
