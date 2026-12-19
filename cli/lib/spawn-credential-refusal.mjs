// What `dure run` says when the backend refused to start an agent because of
// its account, and what to do: the login of a provider that keeps it in the
// account's folder, settings files that can't be written, or a mistake in the
// provider's own. The backend names no folder.
const BLOCKED_LINK = "The account folder has its own files, folders or links where Dure shares provider state. " +
  "Registering the same folder again won't clear the conflict. Leave it intact if a session uses it. " +
  "Sign in separately with dure accounts add PROVIDER --name NEW_NAME on the same backend. " +
  "Start a new Run with --account NEW_ID and omit --idempotency-key or use a new key.";

const ACCOUNT_REFUSALS = {
  credential_overlay_wrong_type: BLOCKED_LINK,
  credential_overlay_wrong_target: BLOCKED_LINK,
  credential_overlay_io: "Dure couldn't inspect the account's shared folders. Check that the backend user can " +
    "read and enter both the provider's and the account's folders, then try again.",
  credential_overlay_source_untrusted: "Dure couldn't verify the provider's shared files. Check that the backend " +
    "user owns them and that each shared folder in the provider's home is a real directory.",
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

/** Only reviewed codes select advice. The remote message stays private. */
export function accountRefusal(code) {
  return Object.hasOwn(ACCOUNT_REFUSALS, code) ? { message: ACCOUNT_REFUSALS[code] } : undefined;
}

/** The text for a spawn request the backend refused with `error`. */
export function spawnUnavailableText(error) {
  const code = error.remoteCode ?? error.code;
  const said = accountRefusal(code)?.message ?? error.message;
  return `Dure agent spawn unavailable: ${code}${said ? `\n${said}` : ""}`;
}
