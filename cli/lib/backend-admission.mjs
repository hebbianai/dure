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
const ADMISSION_RETRY_PAUSES_MS = [250, 1_000, 3_000];

/** Wraps `error` with a retry-exhausted `nextStep` sentence unless it is not a
 * transport error or already explains a wait for a previous backend. */
export function withRetryNextStep(error, pauses, sentence, elapsedMs) {
  if (!(error instanceof BackendTransportError) || error.details?.waitsForPrevious) return error;
  const pauseTotal = pauses.reduce((total, ms) => total + ms, 0);
  const durationMs = Number.isFinite(elapsedMs) ? Math.max(pauseTotal, elapsedMs) : pauseTotal;
  const seconds = Number.isFinite(elapsedMs)
    ? Math.max(1, Math.round(durationMs / 1_000))
    : Math.round(durationMs / 1_000);
  return new BackendTransportError(error.code, {
    details: {
      ...error.details,
      nextStep: `${sentence(seconds)}; run the same command again shortly`,
    },
  });
}

/** The last refusal, saying how long it lasted. The request never ran, so the
 * same command can be run again. One that names an older backend it waits for
 * says so already. */
function stillRefused(error, refusal, pauses, elapsedMs) {
  return withRetryNextStep(error, pauses, STILL_REFUSED[refusal], elapsedMs);
}

/** The result of `request()`, sent again after each pause while `retryable`
 * accepts the failure (by default, while the backend refuses it at admission).
 * Any other failure is thrown as it is, and an exhausted refusal says how long
 * it lasted. A refusal at admission ran nothing, so a request that changes
 * something may be sent again as well, when its operation answers these codes
 * only there and never after it acted. */
export async function requestPastAdmission(request, {
  pauses = ADMISSION_RETRY_PAUSES_MS,
  pause = sleep,
  clock = Date.now,
  canRetry = () => true,
  retryable,
  budgetMs,
  onExhausted,
} = {}) {
  const startedAt = clock();
  for (let attempt = 0; ; attempt += 1) {
    try {
      return await request();
    } catch (error) {
      let token;
      if (retryable) {
        token = retryable(error);
      } else {
        const refusal = backendRefusalCode(error);
        token = BACKEND_ADMISSION_REFUSALS.has(refusal) ? refusal : null;
      }
      if (!token || !canRetry(token)) throw error;
      const elapsedMs = Math.max(0, clock() - startedAt);
      const overBudget =
        Number.isFinite(budgetMs) &&
        attempt > 0 &&
        elapsedMs + (pauses[attempt] ?? 0) >= budgetMs;
      if (attempt === pauses.length || overBudget) {
        const reportedElapsedMs = Number.isFinite(budgetMs) ? elapsedMs : undefined;
        const exhausted = onExhausted?.(error, token, pauses, reportedElapsedMs);
        if (exhausted !== undefined) throw exhausted;
        throw BACKEND_ADMISSION_REFUSALS.has(token)
          ? stillRefused(error, token, pauses, reportedElapsedMs)
          : error;
      }
      if (!canRetry(token, pauses[attempt])) throw error;
      await pause(pauses[attempt]);
      if (!canRetry(token)) throw error;
    }
  }
}

/** The refusals that say how the backend is, not what the request is: it is
 * busy, switching generations, or ran past its own deadline, as while it
 * starts. A backend marks most other refusals `retry_same` as well (any
 * control-plane `BackendDispatchError` built from a string), so the
 * disposition alone would ask again for a request that can never succeed. */
const FOR_NOW = new Set([...BACKEND_ADMISSION_REFUSALS, "backend_request_deadline_exceeded"]);

/** Whether the backend refused `error`'s request for now: one of FOR_NOW,
 * which it says the same request should succeed later (`retry_same`, #3099). */
export function refusedForNow(error) {
  return error instanceof BackendTransportError && error.code === "backend_transport_remote_error" &&
    error.details?.disposition === "retry_same" && FOR_NOW.has(error.details?.code);
}

/** How the requests of one send are asked again within its deadline,
 * `deadlineMs` from now (#3099). `remainingMs()` is what is left of it, or
 * undefined with none. `nextPauseMs(attempt, untilDeadline)` is the pause
 * before try `attempt + 1`, or null when there is none: those of
 * ADMISSION_RETRY_PAUSES_MS, and with `untilDeadline`, for a refusal for
 * now, its last again for as long as the next try still starts within the
 * deadline, by the clock and by the pauses alone. A send waits no longer
 * than one request of it may. */
export function askingAgain({ deadlineMs, clock = Date.now }) {
  const bounded = Number.isFinite(deadlineMs) && deadlineMs > 0;
  const startedAt = clock();
  let paused = 0;
  const remainingMs = () => (bounded ? Math.max(0, deadlineMs - (clock() - startedAt)) : undefined);
  return {
    remainingMs,
    nextPauseMs(attempt, untilDeadline = false) {
      if (attempt >= ADMISSION_RETRY_PAUSES_MS.length && !(untilDeadline && bounded)) return null;
      const waitMs = ADMISSION_RETRY_PAUSES_MS[Math.min(attempt, ADMISSION_RETRY_PAUSES_MS.length - 1)];
      if (bounded && (remainingMs() <= waitMs || paused + waitMs >= deadlineMs)) return null;
      paused += waitMs;
      return waitMs;
    },
  };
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
    left?.profile?.transport?.endpoint?.name === right?.profile?.transport?.endpoint?.name &&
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

// These operations report backend_busy only from admit_request, before
// dispatch. Retry that one request with its original ID, never the switch.
const SWITCH_ADMISSION = new Set(["agent_spawn.list", "agent_runtime.projection.inspect",
  "provider_recovery.get", "agent_runtime.transition"]);

export function switchAdmissionRequest(requestOnce, { pause, signal, now = Date.now }) {
  return (profile, request, options) => {
    if (!SWITCH_ADMISSION.has(request.operation)) return requestOnce(profile, request, options);
    // Admission time comes out of the change's own deadline. A retry
    // must never leave a switch that can apply after the promised wait.
    const atRest = request.body?.atRest;
    const deadline = atRest?.withinMs ? now() + atRest.withinMs : undefined;
    const remaining = () => deadline === undefined ? Infinity : deadline - now();
    return requestPastAdmission(() => requestOnce(profile, deadline === undefined ? request : {
      ...request, body: { ...request.body, atRest: { ...atRest, withinMs: Math.max(1, remaining()) } },
    }, options), { pause, canRetry: (code, ms = 0) => code === "backend_busy" && !signal?.aborted && remaining() > ms });
  };
}
