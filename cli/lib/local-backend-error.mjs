/**
 * The typed failures of the local backend lifecycle (local-backend.mjs) and
 * the receipt a CLI prints for one. A lifecycle failure carries a status and,
 * when this CLI cannot go on, the action that replaces it.
 */

const MESSAGES = Object.freeze({
  local_backend_login_environment_unavailable:
    "could not resolve the login-shell provider PATH; review shell startup and retry",
  local_backend_binding_receipt_invalid:
    "the local backend returned an invalid binding receipt",
  local_backend_binding_receipt_mismatch:
    "the local backend binding receipt does not match the selected agent",
  local_backend_descriptor_changed:
    "the local backend descriptor changed while it was read; retry this operation",
  local_backend_descriptor_invalid: "the local backend descriptor is invalid",
  local_backend_descriptor_unavailable:
    "the local backend descriptor is unavailable",
  local_backend_descriptor_unsafe:
    "the local backend descriptor is not an owner-only regular file",
  local_backend_catalog_changed:
    "the backend profile catalog changed during local backend upgrade",
  local_backend_control_plane_build_mismatch:
    "the installed control-plane build does not match this CLI",
  local_backend_control_plane_capabilities_mismatch:
    "the installed control-plane capabilities do not match this CLI",
  local_backend_control_plane_identity_invalid:
    "the installed control-plane identity receipt is invalid",
  local_backend_executable_invalid:
    "the local backend executable path must be absolute",
  local_backend_executable_changed:
    "the local backend executable changed during replacement",
  local_backend_executable_missing:
    "the installed local backend executable is missing",
  local_backend_hmux_binding_unavailable:
    "the selected agent has no exact managed Hmux binding",
  local_backend_hmux_discovery_root_invalid:
    "the Hmux discovery root must be an existing absolute directory",
  local_backend_hmux_executable_invalid:
    "the Hmux executable must resolve to an executable regular file",
  local_backend_hmux_runtime_executable_invalid:
    "the Hmux runtime executable must resolve to an executable regular file",
  local_backend_root_unsafe:
    "the local backend root must be an owner-only directory",
  local_backend_replacement_intent_changed:
    "the local backend replacement intent changed while it was read",
  local_backend_replacement_intent_conflict:
    "a different local backend replacement intent already exists",
  local_backend_replacement_intent_invalid:
    "the local backend replacement intent is invalid",
  local_backend_replacement_intent_unavailable:
    "the local backend replacement intent is unavailable",
  local_backend_replacement_intent_unsafe:
    "the local backend replacement intent is not owner-only",
  local_backend_replacement_downgrade:
    "the local backend replacement target is older than the running service",
  cli_update_required:
    "update Dure App, then run `dure install --global` to refresh the verified CLI bundle",
  recovering: "the local backend is switching to a verified generation; retry this operation",
  local_backend_upgrade_rejected:
    "the owned local backend could not be upgraded safely",
  local_backend_unavailable: "the local backend is unavailable",
  local_backend_activation_not_managed:
    "only the canonical managed local backend can activate this CLI bundle",
  cli_older_than_backend:
    "this dure CLI is older than the running Dure backend, which no longer serves it",
});

export class LocalBackendError extends Error {
  /** `currentCli` names the current CLI of this one's channel when that is
   * another build (runtime-diagnostics.mjs `currentChannelLauncher`). */
  constructor(code, { currentCli, ...options } = {}) {
    super(localBackendMessage(code, currentCli), options);
    this.code = code;
    if (currentCli) this.currentCli = currentCli;
    this.name = "LocalBackendError";
  }
}

function localBackendMessage(code, currentCli) {
  const message = MESSAGES[code] ?? "the local backend operation failed";
  if (code !== "cli_older_than_backend") return message;
  return `${message}; ${currentCli
    ? `run the current Dure CLI instead: ${currentCli}`
    : MESSAGES.cli_update_required}`;
}

/** What replaces an out-of-date CLI. A managed Session keeps the CLI it
 * started with, so after an update its channel already has the current one;
 * otherwise Dure App and its CLI bundle need the update. */
function cliUpdateAction(currentCli) {
  return currentCli
    ? { label: "Use the current Dure CLI", command: currentCli }
    : { label: "Update Dure App", command: "dure install --global" };
}

const LIFECYCLE = Object.freeze({
  recovering: () => ({ status: "recovering", retryable: true }),
  cli_update_required: () => ({
    status: "cli_update_required", retryable: false, action: cliUpdateAction(),
  }),
  cli_older_than_backend: (error) => ({
    status: "cli_update_required", retryable: false, action: cliUpdateAction(error.currentCli),
  }),
});

export function localBackendErrorReport(error) {
  const typed =
    error instanceof LocalBackendError
      ? error
      : new LocalBackendError("local_backend_unavailable");
  const boundary = LIFECYCLE[typed.code]?.(typed) ?? {};
  return {
    schemaVersion: 1,
    apiVersion: "dure.local-backend/v1",
    kind: boundary.status
      ? "dure.local_backend.receipt"
      : "dure.local_backend.error",
    profile: null,
    ...boundary,
    error: { code: typed.code, message: typed.message },
  };
}
