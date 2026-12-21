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

/** A change that restarts the session on its own login, such as a project
 * move, checks that login before anything stops. The account registry's
 * refusal then names one of the failures above, as the backend maps it for a
 * running session. Claude's Chat runtime names the same two in its own codes,
 * as a Resume's reason. A Rust test reads this map too (#2662). */
export const OWN_LOGIN_REFUSALS = Object.freeze({
  provider_credential_profile_unavailable: "managed_provider_credential_unavailable",
  provider_credential_profile_stale_generation: "managed_provider_credential_stale",
  claude_conversation_credential_unavailable: "managed_provider_credential_unavailable",
  claude_conversation_credential_stale: "managed_provider_credential_stale",
});

/** The login failure a refusal of the session's own login names, if any. */
export const ownLoginFailure = (code) =>
  Object.hasOwn(OWN_LOGIN_REFUSALS, code ?? "") ? OWN_LOGIN_REFUSALS[code] : undefined;

/** The login failure a Resume refused for the session's own login names as
 * its `reasonCode`: one of the failures above, or another runtime's code for
 * one of them. Undefined for any other code, which clients read as before
 * (#2662). */
export const resumeLoginFailure = (reasonCode) =>
  AGENT_LOGIN_FAILURES.includes(reasonCode) ? reasonCode : ownLoginFailure(reasonCode);
