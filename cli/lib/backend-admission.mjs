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
