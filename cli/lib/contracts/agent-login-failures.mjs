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
 * running session; a Rust test reads this map too (#2662). */
export const OWN_LOGIN_REFUSALS = Object.freeze({
  provider_credential_profile_unavailable: "managed_provider_credential_unavailable",
  provider_credential_profile_stale_generation: "managed_provider_credential_stale",
});

/** The login failure a refusal of the session's own login names, if any. */
export const ownLoginRefusal = (code) =>
  Object.hasOwn(OWN_LOGIN_REFUSALS, code ?? "") ? OWN_LOGIN_REFUSALS[code] : undefined;
