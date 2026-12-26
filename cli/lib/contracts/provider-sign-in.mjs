// A provider's sign-in on a backend's host, as its backend reports it (#1803):
// what `dure accounts add` and the app may show of it. The backend owns the
// sign-in; these only check what it says and what a person types.
import { isDureDomainIdV1 } from "./protocol-identity.mjs";

const STAGES = new Set(["starting", "waiting_for_person", "signed_in", "failed"]);
const ONE_TIME_CODE = /^[A-Z0-9]{3,8}(?:-[A-Z0-9]{3,8})+$/u;
// A line from the provider is shown only when it holds printable characters
// and spaces alone: no control or format character (bidirectional controls,
// zero-width characters), line or paragraph separator or private-use
// character. Any other line is left out, and the sign-in goes on.
const SHORT_LINE = /^[\p{L}\p{M}\p{N}\p{P}\p{S} ]{1,300}$/u;
const PROFILE_DIRECTORY_NAME = /^[A-Za-z0-9_-]{1,160}$/u;
// A name add signs in: a disk that ignores case, as a Mac's does, would take
// codex-Work for codex-work.
const SIGN_IN_NAME = /^[a-z0-9_-]{1,150}$/u;
export const SIGN_IN_ID = /^[0-9a-f]{32}$/u;

export function validProfileDirectory(providerId, directory) {
  const prefix = `${providerId}-`;
  return typeof directory === "string" && PROFILE_DIRECTORY_NAME.test(directory) &&
    directory.startsWith(prefix) && directory.length > prefix.length;
}

/** Whether add may sign a folder in under `name`, its part after PROVIDER-. */
export function validSignInName(name) {
  return typeof name === "string" && SIGN_IN_NAME.test(name);
}

/** A sign-in page as it may be shown: an https address without a user or a
 * port. The backend shows only its provider's own sign-in hosts. */
function validPage(url) {
  if (typeof url !== "string" || url.length > 2048 || !/^https:\/\/[\x21-\x7e]+$/u.test(url)) return false;
  try {
    const page = new URL(url);
    return page.protocol === "https:" && !page.username && !page.password && !page.port &&
      url.startsWith(`https://${page.hostname}`) && /[/?#]|^$/u.test(url.charAt(8 + page.hostname.length));
  } catch {
    return false;
  }
}

const optional = (value, valid) => value === undefined || valid(value);

/** The backend's sign-in, or null when its answer is not the one `target`
 * names: its provider, and its folder and sign-in ID once known. A start
 * refused before it ran has no ID. Anything shown in a terminal is checked to
 * hold only printable characters; a provider's line that does not is left
 * out. */
export function validSignIn(result, { providerId, directory, signInId }) {
  const signIn = result?.schemaVersion === 1 ? result.signIn : undefined;
  const valid = signIn?.providerId === providerId &&
    (signIn.signInId === undefined ? signIn.stage === "failed" && signInId === undefined
      : SIGN_IN_ID.test(signIn.signInId) && (signInId === undefined || signIn.signInId === signInId)) &&
    validProfileDirectory(providerId, signIn.profileDirectoryName) &&
    (directory === undefined || signIn.profileDirectoryName === directory) &&
    Number.isSafeInteger(signIn.revision) && STAGES.has(signIn.stage) &&
    (signIn.stage !== "waiting_for_person" || signIn.url !== undefined) &&
    typeof signIn.asksForCode === "boolean" && Number.isSafeInteger(signIn.expiresAtMs) &&
    optional(signIn.url, validPage) &&
    optional(signIn.code, (code) => typeof code === "string" && ONE_TIME_CODE.test(code)) &&
    optional(signIn.notice, (notice) => typeof notice === "string") &&
    optional(signIn.registeredAs, isDureDomainIdV1) &&
    optional(signIn.failure, (failure) => isDureDomainIdV1(failure?.code) &&
      optional(failure.message, (message) => typeof message === "string"));
  if (!valid) return null;
  const { notice, failure, ...rest } = signIn;
  const line = (text) => (SHORT_LINE.test(text) ? text : undefined);
  return { ...rest, ...(notice !== undefined && line(notice) ? { notice } : {}),
    ...(failure ? { failure: { code: failure.code,
      ...(failure.message !== undefined && line(failure.message) ? { message: failure.message } : {}) } } : {}) };
}

/** A code a page shows, as the backend takes it: one word without control
 * characters. */
export function validAnswer(code) {
  return typeof code === "string" && /^[^\p{Cc}\s]{1,512}$/u.test(code);
}
