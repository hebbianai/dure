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
