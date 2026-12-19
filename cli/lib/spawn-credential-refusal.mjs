// What `dure run` says when an agent didn't start because of its account, and
// what to do.
import { hostSignInCommand } from "./accounts-by-hand.mjs";

// The backend refused the request: the login of a provider that keeps it in
// the account's folder, settings files that can't be written, or a mistake in
// the provider's own. The backend names no folder.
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

/** Codex's answer at a chat launch that it has no login it can use: none is
 * stored, or Codex can no longer renew the stored one. */
export const CODEX_LOGIN_UNAVAILABLE = "codex_app_server_credential_unavailable";

/** The text for a `dure run` whose launch stopped at a Codex login that can't
 * be used, from its report: which login, how to start on another and how to
 * keep the Run. Null for any other Run. A key keeps the account it was used
 * with, and the Run's branch stays, so another account takes new ones. */
export function runLoginGuidance({ receipt, source }) {
  if (receipt?.recovery?.error_code !== CODEX_LOGIN_UNAVAILABLE) return null;
  const { providerId, executionProfile, idempotencyKey, worktree } = receipt.plan.request;
  const registered = executionProfile?.kind === "credential_reference";
  const [login, signIn] = registered
    ? [`${providerId} account ${executionProfile.reference_id}`, "sign that account in again (see dure accounts help)"]
    : [`${providerId}'s default login`, `sign in on that host with ${hostSignInCommand(providerId)}`];
  return [
    `${login} isn't signed in on backend ${source.profileId}, or its sign-in expired.` +
      (registered ? "" : " A Run uses that login unless --account or the app selects another one."),
    "To start on another account, run the command again with --account ACCOUNT" +
      (worktree.kind === "dedicated"
        ? `, a new --idempotency-key and, because this Run made the branch ${worktree.branch}, another --worktree name ` +
          "(or --branch, if you named the branch). "
        : " and a new --idempotency-key. ") +
      `dure accounts list ${providerId} --backend ${source.profileId} shows the accounts.`,
    `To keep this Run, ${signIn}, then run the same command with --idempotency-key ${idempotencyKey}.`,
  ].join("\n");
}
