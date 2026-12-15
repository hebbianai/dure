// What `dure run` says when the backend refused to start an agent. A refused
// account login of a provider that keeps an account's login in the account's
// folder says what to do; the backend names no file.
const ACCOUNT_LOGIN_REFUSALS = {
  provider_account_login_exposed: "The account's sign-in can be read by other users of this computer, so Dure " +
    "won't start the provider with it. Sign the account in again with dure accounts add, or remove it with " +
    "dure accounts remove.",
  provider_account_login_untrusted: "The account's sign-in is not a private file of this user, so Dure won't " +
    "start the provider with it. Remove the account with dure accounts remove and add it again.",
};

/** The text for a spawn request the backend refused with `error`. */
export function spawnUnavailableText(error) {
  const code = error.remoteCode ?? error.code;
  const said = Object.hasOwn(ACCOUNT_LOGIN_REFUSALS, code) ? ACCOUNT_LOGIN_REFUSALS[code] : error.message;
  return `Dure agent spawn unavailable: ${code}${said ? `\n${said}` : ""}`;
}
