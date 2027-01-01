/** Every `reasonCode` the backend gives on `agent_runtime_source_retained`
 * when the session's own login failed: the stop needed that login and could
 * not use it, so the session runs on as it was (#2662). The
 * `managed_provider_credential_*` codes come from preparing the account, the
 * `codex_app_server_credential_*` ones from Codex's answer about its sign-in.
 * The CLI and the desktop app word each one, and a Rust test reads this file. */
export const AGENT_LOGIN_FAILURES = Object.freeze([
  "managed_provider_credential_unavailable",
  "managed_provider_credential_stale",
  "codex_app_server_credential_unavailable",
  "codex_app_server_credential_stale",
]);

/** Why the session's own login can't be used, by its failure: the words the
 * CLI says for each, one line each. A Rust test reads them too, so the
 * backend tells a parent Agent the same (#2662). */
export const OWN_LOGIN_WORDS = Object.freeze({
  managed_provider_credential_unavailable: "The session's account can't be used on this backend: its folder is missing from the accounts in this backend's Dure home, or the account isn't registered here.",
  managed_provider_credential_stale: "The session's account was registered again since the session started, so the session no longer runs on the login it names.",
  codex_app_server_credential_unavailable: "The session's provider says nobody is signed in to its account.",
  codex_app_server_credential_stale: "The session's provider runs on another account folder than the one the session names.",
});

/** Why an account can't be used when a check of its folder failed, by the
 * check a refusal names beside its code as `reasonCheck`, and what fixes it:
 * the end of one sentence that says whose account can't be used on this
 * backend (`ownLoginWords`), naming what to fix, never where. The list is
 * closed: a check this client doesn't know reads as before. A Rust test
 * reads these words too, so the backend tells a parent Agent the same
 * (#2662). */
export const PREPARATION_CHECK_WORDS = Object.freeze({
  credential_overlay_wrong_type: "its folder has its own files, folders or links where Dure shares the provider's, so leave active files intact and use another account or sign in separately.",
  credential_overlay_wrong_target: "its folder has its own files, folders or links where Dure shares the provider's, so leave active files intact and use another account or sign in separately.",
  credential_overlay_io: "Dure couldn't inspect its shared folders, so check that the backend's user can read and enter the provider's folder and the account's.",
  credential_overlay_source_untrusted: "Dure couldn't verify the provider's shared files, so check that the backend's user owns them and that each shared folder in the provider's home is a real folder.",
  credential_overlay_home_unreadable: "the provider's own settings file, which its settings come from, has a mistake in it, so correct that file.",
  credential_overlay_unwritable: "Dure couldn't write its settings files, so free some disk space or let the backend's user write in the account's folder.",
  provider_account_login_exposed: "other users of this computer can read its sign-in, so sign the account in again.",
  provider_account_login_untrusted: "its sign-in is not a private file of this user, a link for example, so remove the account and add it again.",
  provider_account_login_unreadable: "Dure couldn't check that its sign-in is private, so check that the backend's user can read the account's folder.",
  credential_file_untrusted: "its sign-in file is a link or another file that isn't private to this user, so add the account again under a different name and sign in.",
  credential_directory_untrusted: "its folder, or Dure's accounts folder, is a link or isn't private to the backend's user, so make it a real folder that only that user can open.",
  credential_changeable_by_others: "other accounts of this computer may change its folder, its sign-in or settings, or Dure's or the provider's own folder, so take their access away under Properties, Security, and check the settings for anything you didn't add.",
});

const SIGN_IN_FILE = "the account's sign-in file is a private file of the backend's user, not a link.";
const OWN_ENTRIES_MOVED = "the account folder's own files, folders or links where Dure shares the provider's are moved out of it.";
/** What a change the backend already admitted waits on when its new login
 * failed a check of the account's folder, by the check the refusal names as
 * `pendingCheck`: the end of "It finishes once …". The keys are those above.
 * The change is under way and finishes by itself, so these words say what to
 * fix in place, never to try again, and never to add the account again or
 * under another name: the change keeps the account it was admitted with
 * (#2662). */
export const PENDING_CHECK_WORDS = Object.freeze({
  credential_overlay_wrong_type: OWN_ENTRIES_MOVED,
  credential_overlay_wrong_target: OWN_ENTRIES_MOVED,
  credential_overlay_io: "the backend's user can read and enter the provider's folder and the account's.",
  credential_overlay_source_untrusted: "the backend's user owns the provider's shared files and each shared folder in the provider's home is a real folder.",
  credential_overlay_home_unreadable: "the mistake in the provider's own settings file is corrected.",
  credential_overlay_unwritable: "there is free disk space and the backend's user can write in the account's folder.",
  provider_account_login_exposed: "the account is signed in again.",
  provider_account_login_untrusted: SIGN_IN_FILE,
  provider_account_login_unreadable: "the backend's user can read the account's folder.",
  credential_file_untrusted: SIGN_IN_FILE,
  credential_directory_untrusted: "the account's folder and Dure's accounts folder are real folders that only the backend's user can open.",
  credential_changeable_by_others: "other accounts of this computer can no longer change the account's folder, its sign-in or settings, or Dure's or the provider's own folder.",
});

/** A change that restarts the session on its own login, such as a project
 * move, checks that login before anything stops. The account registry's
 * refusal then names one of the failures above, as the backend maps it for a
 * running session. A Rust test reads this map too (#2662). */
export const OWN_LOGIN_REFUSALS = Object.freeze({
  provider_credential_profile_unavailable: "managed_provider_credential_unavailable",
  provider_credential_profile_stale_generation: "managed_provider_credential_stale",
});

/** Claude's Chat runtime names the same two failures in its own codes, which
 * a Resume gives as its `reasonCode`. Only a Resume reads this map, so the
 * other callers of `ownLoginFailure` are unchanged. A Rust test reads it too
 * (#2662). */
export const RESUME_LOGIN_REFUSALS = Object.freeze({
  claude_conversation_credential_unavailable: "managed_provider_credential_unavailable",
  claude_conversation_credential_stale: "managed_provider_credential_stale",
});

const mapped = (map, code) => (Object.hasOwn(map, code ?? "") ? map[code] : undefined);

/** The login failure a refusal of the session's own login names, if any. */
export const ownLoginFailure = (code) => mapped(OWN_LOGIN_REFUSALS, code);

/** The login failure a Resume refused for the session's own login names as
 * its `reasonCode`: one of the failures above, or Claude's code for one of
 * them. Undefined for any other code, which clients read as before
 * (#2662). */
export const resumeLoginFailure = (reasonCode) =>
  AGENT_LOGIN_FAILURES.includes(reasonCode) ? reasonCode : mapped(RESUME_LOGIN_REFUSALS, reasonCode);

/** Why the session's own login can't be used, by its failure: the check its
 * account's folder failed, `check`, when the login can't be used and the
 * check is one this client words, else the failure's own words. */
export const ownLoginWords = (failure, check) =>
  failure === "managed_provider_credential_unavailable" && preparationCheck(check)
    ? `The session's account can't be used on this backend: ${PREPARATION_CHECK_WORDS[check]}`
    : OWN_LOGIN_WORDS[failure];

/** What an admitted change whose new login can't be used waits on, by the
 * check the refusal names as `pendingCheck`, when this client words it;
 * undefined otherwise, which reads as before (#2662). */
export const pendingLoginWords = (failure, check) =>
  failure === "managed_provider_credential_unavailable" && preparationCheck(check)
    ? PENDING_CHECK_WORDS[check] : undefined;

/** `check` when it is one this client words, else undefined. */
export const preparationCheck = (check) => (Object.hasOwn(PREPARATION_CHECK_WORDS, check ?? "") ? check : undefined);

/** Whether switching the session to its own account again clears this
 * failure: the switch reads the account's registered login anew. Only a
 * login registered again since the session started clears that way. A
 * Codex session on another account folder doesn't, since a switch to the
 * account it names answers that nothing changed (#2662). */
export const clearsBySwitchingAgain = (failure) => failure === "managed_provider_credential_stale";
