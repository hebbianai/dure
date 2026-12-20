/** A backend that can't prepare an account's folder for a launch names the
 * check as `code: sentence`. The sentence says what it found there and what
 * to do, and it has no path (#1319). A start's refusal carries it as its code
 * and message. A switch's keeps the account registry's code and carries it
 * as its message (#2733). The CLI and the desktop app read it here, so a
 * start and a switch say the same thing. */
const CHECK = /\b(?:credential_overlay|provider_account_login)_[a-z_]+: ([^\n]+)$/;

/** The backend's words for entries of the account folder's own where Dure
 * links the shared ones from the provider's home (provider-profile's
 * `blocked_error`): one name, "a and b", or "a, b and 3 more". A client's
 * own text that repeats them reads the same. */
const OWN_ENTRIES = new RegExp(
  "\\bthe account folder has its own ([\\w.-]+(?:, [\\w.-]+)*(?: and (?:\\d+ more|[\\w.-]+))?) where Dure " +
    "links the shared ones from the provider's home; move them out of the folder and try again\\.?$",
  "i",
);

/** The sentence of the check `text` ends with, without its closing period.
 * Undefined when it names none, or when the sentence has a path, which stays
 * on its host. */
export function accountPreparationCheck(text) {
  const sentence = typeof text === "string" ? CHECK.exec(text)?.[1].trim() : undefined;
  return sentence && !/[/\\~]/.test(sentence) ? sentence.replace(/\.$/, "") : undefined;
}

/** The entries of the account folder's own that keep Dure from linking the
 * shared ones there, as the backend lists them, for a client to word in its
 * own language. Undefined for any other text: nothing else of it is shown. */
export function accountFolderEntries(text) {
  return typeof text === "string" ? OWN_ENTRIES.exec(text)?.[1] : undefined;
}

/** The CLI's sentence for those entries, which is the backend's: what they
 * are and what to do. Only their names come from `text`. */
export function accountFolderSentence(text) {
  const entries = accountFolderEntries(text);
  return entries && `The account folder has its own ${entries} where Dure links the shared ones from the ` +
    "provider's home; move them out of the folder and try again.";
}
