// What `dure run` says when an agent didn't start because of its account, and
// what to do.
import { hostSignInCommand } from "./accounts-by-hand.mjs";
import {
  accountFolderSentence,
  OWN_ENTRY_CHECKS,
} from "./contracts/account-preparation-check.mjs";
import { isDureDomainIdV1 } from "./contracts/protocol-identity.mjs";
import { PROVIDERS } from "./contracts/provider-catalog.mjs";
import { dureCommandLine, quoteArgument } from "./dure-command-line.mjs";

// Marks a refusal message already produced by `accountRefusal` so
// `spawnUnavailableText` preserves contextual guidance without bypassing
// sanitization on unreviewed error objects. Stays out of JSON output.
const reviewedAccountRefusal = Symbol("reviewed account refusal");

/** Codex's answer that it has no login it can use for a chat: none is stored,
 * or Codex can no longer renew the stored one. */
export const CODEX_LOGIN_UNAVAILABLE = "codex_app_server_credential_unavailable";
export const MULTIPLE_ACCOUNTS_UNSUPPORTED = "credential_multiple_accounts_unsupported";
export const ONE_SIGN_IN_ON_WINDOWS =
  "On Windows, only Codex and Claude can have more than one account for now. Other agents use this computer's sign-in.";

// The backend refused the request: the login of a provider that keeps it in
// the account's folder, settings files that can't be written, or a mistake in
// the provider's own. A backend that names no entries of the folder's own
// gets this advice.
const BLOCKED_LINK = "The account folder has its own files, folders or links where Dure shares provider state. " +
  "Registering the same folder again won't clear the conflict. Leave it intact if a session uses it. " +
  "Sign in separately with dure accounts add PROVIDER --name NEW_NAME on the same backend. " +
  "Start a new Run with --account NEW_ID and omit --idempotency-key or use a new key.";

export const CHANGEABLE_BY_OTHERS = "credential_changeable_by_others";
export const CLOSE_TO_OTHERS = "Look under Properties, Security at .dure and the provider's own folder (.codex or " +
  ".claude) in your user folder, and in .dure at the accounts folder, the account's own folder and the sign-in " +
  "and settings files in it. Take the other accounts' access away, check the settings for anything you didn't " +
  "add, then run the command again.";

const NAME = "[\\p{Alphabetic}\\p{N}._-]{1,128}";
// How provider-profile's `changeable_by_others` names a folder or file.
const CHANGEABLE = new RegExp(
  `may change ((?:Dure's own folder|your user folder's) ${NAME}|${NAME} in ${NAME})\\. Take their access away`, "u");

/** What to do about a folder or file that other accounts of `computer` may
 * change. Names the one that the backend's `message` names, and nothing else of
 * it; `uses` says it without one, and `so` what didn't happen. */
export function takeAccessAway(message, { computer = "this computer", uses = "what this account uses", so = "" } = {}) {
  const named = typeof message === "string" ? CHANGEABLE.exec(message)?.[1] : undefined;
  return `Other accounts on ${computer} may change ${named ?? uses}${so}. ` + (named
    ? "Take their access away under its Properties, Security. Check the settings there for anything you didn't " +
      "add, then run the command again."
    : CLOSE_TO_OTHERS);
}

const ACCOUNT_REFUSALS = {
  [MULTIPLE_ACCOUNTS_UNSUPPORTED]: `${ONE_SIGN_IN_ON_WINDOWS} Run the command again without --account.`,
  credential_overlay_wrong_type: BLOCKED_LINK,
  credential_overlay_wrong_target: BLOCKED_LINK,
  [CHANGEABLE_BY_OTHERS]: takeAccessAway(undefined, { so: ", so nothing was started" }),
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
  // Codex was asked before the Run was recorded (#3532).
  [CODEX_LOGIN_UNAVAILABLE]: "No one is signed in to Codex on the account this Run would use, so nothing was " +
    "started. Sign in to it (see dure accounts help) or choose another one with --account ACCOUNT, then run the " +
    "command again. dure accounts list codex shows the accounts; give it the same --backend as the Run.",
  codex_app_server_credential_stale: "Codex on that computer is using a different sign-in than the account's, so " +
    "nothing was started. Choose another account with --account ACCOUNT, or sign in to this one again (see dure accounts help), then run " +
    "the command again.",
};

/** Safe, copy-pasteable CLI commands for recovering from an occupied account
 * folder, shared by spawn refusals and `dure accounts list` (#5218). */
export function blockedAccountCommands({ providerId, accountId, backendId }) {
  const backendArgs = typeof backendId === "string" && backendId.length > 0 && backendId !== "local"
    ? ["--backend", backendId]
    : [];
  const provider = isDureDomainIdV1(providerId) ? providerId : "PROVIDER";
  const canSignIn = provider === "PROVIDER" ||
    (Object.hasOwn(PROVIDERS, provider) && PROVIDERS[provider].backendSignIn === true);
  const separateSignIn = canSignIn
    ? `${dureCommandLine(["accounts", "add", provider, ...backendArgs])} --name <new-name>`
    : `${dureCommandLine(["accounts", "register", provider, ...backendArgs])} --dir ${provider}-<new-name>`;
  return {
    list: dureCommandLine(["accounts", "list", provider, ...backendArgs]),
    separateSignIn,
    ...(isDureDomainIdV1(accountId)
      ? { forget: dureCommandLine(["accounts", "forget", provider, "--account", accountId, ...backendArgs]) }
      : {}),
  };
}

/** Guidance for an account folder blocked by its own conflicting entries.
 * Names the affected account and offers `accounts forget` only when the
 * refused account is known (`accountId` from the backend or an explicit
 * `--account` pick); otherwise points to `dure accounts list` (#5218). */
function occupiedAccountGuidance({ code, message, accountId, providerId, backendId, alternative }) {
  const sentence = accountFolderSentence({ code, message });
  const fallback = "The account folder has its own files, folders or links where Dure shares provider state. " +
    "Registering the same folder again won't clear the conflict. Leave it intact if a session uses it.";
  const prefix = accountId ? `Account ${accountId} cannot be used. ` : "";
  const conflict = `${prefix}${sentence ?? fallback}`;
  const commands = blockedAccountCommands({ providerId, accountId, backendId });
  const otherStep = alternative
    ? `Use another account: start a new Run with --account ${quoteArgument(alternative)} (omit --idempotency-key or use a new key).`
    : `List accounts: ${commands.list}, then start a new Run with --account <other-account> (omit --idempotency-key or use a new key).`;
  const addStep = `Sign in separately: ${commands.separateSignIn}`;
  const forgetStep = accountId && commands.forget
    ? `To stop Dure from picking ${accountId} while leaving its folder intact: ${commands.forget}`
    : undefined;
  return [conflict, otherStep, addStep, forgetStep].filter(Boolean).join("\n");
}

/** Only reviewed codes select advice. The remote `message` stays private,
 * but for the entries of the account folder that block its shared links,
 * which a start names as a switch does (#1319, #2733, #5218). */
export function accountRefusal(code, message, { accountId, providerId, backendId, alternative } = {}) {
  if (!Object.hasOwn(ACCOUNT_REFUSALS, code)) return undefined;
  const validAccount = isDureDomainIdV1(accountId) ? accountId : undefined;
  const validProvider = isDureDomainIdV1(providerId) ? providerId : undefined;
  if (OWN_ENTRY_CHECKS.includes(code) && (validAccount || validProvider)) {
    const validAlternative = isDureDomainIdV1(alternative) ? alternative : undefined;
    return {
      [reviewedAccountRefusal]: true,
      ...(validAccount ? { accountId: validAccount } : {}),
      message: occupiedAccountGuidance({
        code,
        message,
        accountId: validAccount,
        providerId: validProvider,
        backendId,
        alternative: validAlternative,
      }),
    };
  }
  if (code === MULTIPLE_ACCOUNTS_UNSUPPORTED && PROVIDERS[providerId]?.accountsOnWindows) {
    return {
      [reviewedAccountRefusal]: true,
      message: `The backend predates several ${providerId} accounts on Windows. Update Dure there, or run the ` +
        "command again without --account.",
    };
  }
  return {
    [reviewedAccountRefusal]: true,
    message: code === CHANGEABLE_BY_OTHERS
      ? takeAccessAway(message, {
        ...(backendId && backendId !== "local" ? { computer: `backend ${backendId}'s computer` } : {}),
        so: ", so nothing was started",
      })
      : accountFolderSentence({ code, message }) ?? ACCOUNT_REFUSALS[code],
  };
}

/** The text for a spawn request the backend refused with `error`. */
export function spawnUnavailableText(error) {
  const code = error.remoteCode ?? error.code;
  const said = error?.[reviewedAccountRefusal] === true
    ? error.message
    : (accountRefusal(code, error.message)?.message ?? error.message);
  return `Dure agent spawn unavailable: ${code}${said ? `\n${said}` : ""}`;
}

/** The text for a `dure run` whose launch stopped at a Codex login that can't
 * be used after the Run was recorded, from its report: which login, how to start on another and how to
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
