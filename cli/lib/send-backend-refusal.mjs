import { backendRequestFailure } from "./backend-request-failure.mjs";

const SEND_BACKEND_UNAVAILABLE = "dure_send_backend_unavailable";

/** Profile selections that find no such backend on this machine, so nothing
 * there can know the target. */
const UNCONFIGURED_BACKEND = new Set(["backend_profiles_config_missing", "backend_profiles_selection_not_found"]);

/** Whether this machine has no backend a send selected: no Run, conversation
 * or recorded choice of the target can be there, and the send goes on
 * without asking. */
export function sendBackendUnconfigured(backend) {
  return UNCONFIGURED_BACKEND.has(backend?.error?.code);
}

/**
 * The backend a `dure send` selected, or the refusal of a send that cannot use
 * it. Terminal input reads the target's send delivery there and a tracked
 * message is stored there, so neither route is a way around the other; the
 * selection's own failure, such as a CLI older than the running backend
 * (local-backend-error.mjs), says what to do instead.
 */
export function requireSendBackend(backend) {
  if (backend?.profile && !backend.error) return backend;
  const { code, message } = backendRequestFailure(backend?.error);
  throw Object.assign(
    new Error(`The backend cannot be used (${code}): ${message}. Nothing was sent.`),
    { code: SEND_BACKEND_UNAVAILABLE, cause: backend?.error },
  );
}

export function isSendBackendUnavailable(error) {
  return error?.code === SEND_BACKEND_UNAVAILABLE;
}
