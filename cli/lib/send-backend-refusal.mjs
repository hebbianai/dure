import { backendRequestFailure } from "./backend-request-failure.mjs";
import { refusalLabel } from "./runtime-source-busy.mjs";
import { SendFailure } from "./send-failure.mjs";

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
 * (local-backend-error.mjs), says what to do instead. A backend that answered
 * the selection with a refusal of its own is named by that refusal's code.
 */
export function requireSendBackend(backend) {
  if (backend?.profile && !backend.error) return backend;
  const failure = backendRequestFailure(backend?.error);
  throw new SendFailure(SEND_BACKEND_UNAVAILABLE,
    `The backend cannot be used (${refusalLabel(failure)}): ${failure.message}. Nothing was sent.`,
    { cause: backend?.error });
}

export function isSendBackendUnavailable(error) {
  return error?.code === SEND_BACKEND_UNAVAILABLE;
}
