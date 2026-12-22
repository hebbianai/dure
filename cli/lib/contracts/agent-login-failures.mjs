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

/** Whether switching the session to its own account again clears this
 * failure: the switch reads the account's registered login anew. Only a
 * login registered again since the session started clears that way. A
 * Codex session on another account folder doesn't, since a switch to the
 * account it names answers that nothing changed (#2662). */
export const clearsBySwitchingAgain = (failure) => failure === "managed_provider_credential_stale";
