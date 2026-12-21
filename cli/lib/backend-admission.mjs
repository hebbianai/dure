import { setTimeout as sleep } from "node:timers/promises";
import { BackendTransportError, backendRefusalCode } from "./backend-transport-error.mjs";

/** The backend's refusals of a request it did not take on, each with what it
 * says once asking again for `seconds` did not get past it: its authority is
 * moving to another generation (`recovering`) or every request slot is in use
 * (`backend_busy`). Neither ran the request, and both pass within seconds, so
 * the same request may be sent again (control-plane `admit_request`). */
const STILL_REFUSED = Object.freeze({
  recovering: (seconds) => `It was still switching to a new generation after about ${seconds} s`,
  backend_busy: (seconds) => `All its request slots stayed in use for about ${seconds} s`,
});

export const BACKEND_ADMISSION_REFUSALS = new Set(Object.keys(STILL_REFUSED));

/** The pauses before each repeat of a refused request, about four seconds in
 * all: a busy backend frees a slot sooner, and one switching generations
 * hands over in that time. */
export const ADMISSION_RETRY_PAUSES_MS = [250, 1_000, 3_000];

/** The last refusal, saying how long it lasted. The request never ran, so the
 * same command can be run again. One that names an older backend it waits for
 * says so already. */
function stillRefused(error, refusal, pauses) {
  if (error.details.waitsForPrevious) return error;
  const seconds = Math.round(pauses.reduce((total, ms) => total + ms, 0) / 1_000);
  return new BackendTransportError(error.code, { details: { ...error.details,
    nextStep: `${STILL_REFUSED[refusal](seconds)}; run the same command again shortly` } });
}

/** The result of `request()`, sent again after each pause while the backend
 * refuses it at admission. Any other failure is thrown as it is, and the last
 * refusal says how long it lasted. A refusal at admission ran nothing, so a
 * request that changes something may be sent again as well, when its
 * operation answers these codes only there and never after it acted. */
export async function requestPastAdmission(request, { pauses = ADMISSION_RETRY_PAUSES_MS, pause = sleep } = {}) {
  for (let attempt = 0; ; attempt += 1) {
    try {
      return await request();
    } catch (error) {
      const refusal = backendRefusalCode(error);
      if (!BACKEND_ADMISSION_REFUSALS.has(refusal)) throw error;
      if (attempt === pauses.length) throw stillRefused(error, refusal, pauses);
    }
    await pause(pauses[attempt]);
  }
}

const GENERATION_REPLACED_ERRORS = new Set([
  "backend_transport_unavailable",
  "backend_transport_generation_mismatch",
]);

function admissionRefusalOf(error) {
  const code =
    backendRefusalCode(error) ??
    (error?.code === "backend_transport_remote_error" ? error?.remoteCode : undefined);
  return BACKEND_ADMISSION_REFUSALS.has(code) ? code : undefined;
}

function isGenerationReplaced(error) {
  return GENERATION_REPLACED_ERRORS.has(error?.code) || admissionRefusalOf(error) === "recovering";
}

function sameBackendGeneration(left, right) {
  return (
    left?.profile?.id === right?.profile?.id &&
    left?.profile?.expected?.generation === right?.profile?.expected?.generation &&
    left?.profile?.transport?.endpoint?.path === right?.profile?.transport?.endpoint?.path
  );
}

/**
 * The result of a read-only `read(backend)` lookup, repeated when the backend
 * is busy or switching generations. When `pickBackend` is provided and a read
 * fails because its chosen backend generation was replaced (`recovering`,
 * `backend_transport_unavailable`, or `backend_transport_generation_mismatch`),
 * this re-picks the current backend and repeats ONLY the read-only lookup
 * (bounded by `pauses`). Never use this for a mutating request that may have
 * reached a backend.
 */
export async function readPastBackendSwitch(
  read,
  { backend, pickBackend, onBackend, pauses = ADMISSION_RETRY_PAUSES_MS, pause = sleep } = {},
) {
  let current = backend;
  let needsPick = false;
  let lastError = null;
  let lastRefusal;
  let pauseIndex = 0;

  for (let attempt = 0; ; attempt += 1) {
    if (needsPick) {
      let next;
      try {
        next = await pickBackend();
      } catch (pickError) {
        if (pickError?.code === "recovering" || pickError?.retryable === true) {
          if (attempt === pauses.length) throw pickError;
          await pause(pauses[Math.min(pauseIndex, pauses.length - 1)]);
          pauseIndex += 1;
          continue;
        }
        throw pickError;
      }
      if (next?.error && (next.error.code === "recovering" || next.error.retryable === true)) {
        if (attempt === pauses.length) {
          return await read(next);
        }
        await pause(pauses[Math.min(pauseIndex, pauses.length - 1)]);
        pauseIndex += 1;
        continue;
      }
      needsPick = false;
      if (!next?.error && next?.profile && sameBackendGeneration(current, next)) {
        if (lastRefusal !== "recovering") throw lastError;
      } else {
        current = next;
        onBackend?.(next);
      }
    }

    try {
      return await read(current);
    } catch (error) {
      const cause = error?.code === "dure_send_target_unreadable" ? error.cause : error;
      const refusal = admissionRefusalOf(cause);
      const replaced = Boolean(pickBackend) && isGenerationReplaced(cause);
      if (!refusal && !replaced) throw error;
      if (attempt === pauses.length) {
        if (refusal && error instanceof BackendTransportError) {
          throw stillRefused(error, refusal, pauses);
        }
        throw error;
      }
      lastError = error;
      lastRefusal = refusal;
      if (replaced) {
        needsPick = true;
        if (refusal === "recovering") {
          await pause(pauses[Math.min(pauseIndex, pauses.length - 1)]);
          pauseIndex += 1;
        }
      } else {
        await pause(pauses[Math.min(pauseIndex, pauses.length - 1)]);
        pauseIndex += 1;
      }
    }
  }
}
