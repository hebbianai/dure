import { backendRequestFailure } from "./backend-request-failure.mjs";

const SEND_BACKEND_UNAVAILABLE = "dure_send_backend_unavailable";

/** Profile selections that find no such backend on this machine. */
const UNCONFIGURED_BACKEND = new Set(["backend_profiles_config_missing", "backend_profiles_selection_not_found"]);

/** Whether a send has no backend to ask, none being selected or this
 * machine having none, so nothing there can say what its target is. Any
 * other failed selection is a backend that cannot be used now, such as one
 * still starting: requireSendBackend refuses it. */
export function hasNoSendBackend(backend) {
  return !backend || UNCONFIGURED_BACKEND.has(backend.error?.code);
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
