// What `dure run` says when the backend refused to start an agent because of
// its account, and what to do: the login of a provider that keeps it in the
// account's folder, settings files that can't be written, or a mistake in the
// provider's own. The backend names no folder.
const ACCOUNT_REFUSALS = {
  credential_overlay_home_unreadable: "The provider's own settings file has a mistake in it, ~/.codex/config.toml or " +
    "~/.claude/settings.json for example, and the account's limits come from there. Codex names the line when you " +
    "run it in your regular terminal; for Claude, run claude doctor. Correct it and run the command again.",
  credential_overlay_unwritable: "Dure couldn't write the account's settings files. The disk may be full, or Dure " +
    "may not write in the account's folder. The settings in the provider's own folder may have changed since the " +
    "account last started, so it doesn't start without them. Run the command again once Dure can write the files.",
  provider_account_login_exposed: "The account's sign-in can be read by other users of this computer, so Dure " +
    "won't start the provider with it. Sign the account in again with dure accounts add, or remove it with " +
    "dure accounts remove.",
  provider_account_login_untrusted: "The account's sign-in is not a private file of this user, so Dure won't " +
    "start the provider with it. Remove the account with dure accounts remove and add it again.",
};

/** The text for a spawn request the backend refused with `error`. */
export function spawnUnavailableText(error) {
  const code = error.remoteCode ?? error.code;
  const said = Object.hasOwn(ACCOUNT_REFUSALS, code) ? ACCOUNT_REFUSALS[code] : error.message;
  return `Dure agent spawn unavailable: ${code}${said ? `\n${said}` : ""}`;
}
