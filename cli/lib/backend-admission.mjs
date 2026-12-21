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
