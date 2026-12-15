import { setTimeout as sleep } from "node:timers/promises";
import { backendRefusalCode } from "./backend-transport-error.mjs";

/** The backend's refusals of a request it did not take on: its authority is
 * moving to another generation (`recovering`) or every request slot is in use
 * (`backend_busy`). Neither ran the request, and both pass within seconds, so
 * the same request may be sent again (control-plane `admit_request`). */
export const BACKEND_ADMISSION_REFUSALS = new Set(["recovering", "backend_busy"]);

function isBackendAdmissionRefusal(error) {
  return BACKEND_ADMISSION_REFUSALS.has(backendRefusalCode(error));
}

/** The pauses before each repeat of a refused read, about four seconds in all:
 * a busy backend frees a slot sooner, and one switching generations hands
 * over in that time. */
const ADMISSION_RETRY_PAUSES_MS = [250, 1_000, 3_000];

/** The result of `read()`, asked again after each pause while the backend
 * refuses it at admission. Any other failure, and the last refusal, is
 * thrown. Only for a request that changes nothing, which repeating cannot
 * apply twice. */
export async function readPastAdmission(read, { pauses = ADMISSION_RETRY_PAUSES_MS, pause = sleep } = {}) {
  for (const pauseMs of pauses) {
    try {
      return await read();
    } catch (error) {
      if (!isBackendAdmissionRefusal(error)) throw error;
    }
    await pause(pauseMs);
  }
  return await read();
}
