/**
 * How `dure send` reaches an Agent, chosen by whoever starts its Run
 * (`dure run --send-delivery inbox`) and recorded on the backend's Run record,
 * which is the only owner. Nothing changes it after the Run starts. An Agent
 * whose Runs record none takes terminal input as before.
 *
 * inbox: only the durable inbox. `dure send` opens a tracked message, refuses
 * options that exist only for terminal input and never falls back to it.
 */
import { readPastAdmission } from "./backend-admission.mjs";
import { backendRefusalCode } from "./backend-transport-error.mjs";
import { AGENT_SPAWN_SEND_DELIVERIES, AGENT_SPAWN_SEND_DELIVERY_CAPABILITY } from "./agent-spawn-query.mjs";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { isDureDomainIdV1 } from "./contracts/protocol-identity.mjs";
import { listRunRecords, sessionAgentIds } from "./run-agent-selection.mjs";
import { hasNoSendBackend, requireSendBackend } from "./send-backend-refusal.mjs";
import { SendFailure } from "./send-failure.mjs";

/** A selector names few Runs; more pages than this are not one Agent's. */
const MAX_RUN_PAGES = 4;

function unreadable(message, cause) {
  return new SendFailure("dure_send_delivery_unreadable", message, { cause });
}

/** The delivery any Run of these Agents recorded, or null when none did.
 * Throws when the backend cannot say, so a send never guesses terminal input
 * for an Agent that may have chosen the inbox. */
export async function recordedSendDelivery({ agentIds, backend, requestBackend }) {
  for (const agentId of agentIds) {
    let cursor;
    for (let page = 0; page < MAX_RUN_PAGES; page += 1) {
      const listed = await listRunRecords({ backend, requestBackend, selector: agentId, cursor });
      if (listed.error) throw unreadable(`its Run records are unavailable (${listed.error.code})`);
      for (const run of listed.page.runs) {
        if (run.agentId !== agentId || run.sendDelivery === undefined) continue;
        if (!AGENT_SPAWN_SEND_DELIVERIES.includes(run.sendDelivery)) {
          throw unreadable(`its Run records a send delivery this Dure CLI does not know (${String(run.sendDelivery).slice(0, 64)}); update Dure`);
        }
        return run.sendDelivery;
      }
      cursor = listed.page.nextCursor;
      if (cursor === null) break;
    }
    if (cursor) throw unreadable(`more than ${MAX_RUN_PAGES} pages of Run records match ${agentId}`);
  }
  return null;
}

/** The send delivery of a `dure send` target: an Agent the app's list or its
 * backend names, or an exact Session, mapped to the Agents bound to it. A
 * backend that cannot record the choice (it does not advertise the
 * capability) has none; one that cannot be used refuses the send
 * (send-backend-refusal.mjs). The read changes nothing, so it is asked again
 * while the backend is busy or switching generations (backend-admission.mjs).
 * `pause` waits between those tries. */
export async function sendTargetDelivery({ target, backend, requestBackend = performBackendProfileRequest, pause }) {
  // No Run on a backend this machine does not have recorded a choice.
  if (hasNoSendBackend(backend)) return null;
  requireSendBackend(backend);
  if (!backend.profile.expected?.capabilities?.includes(AGENT_SPAWN_SEND_DELIVERY_CAPABILITY)) return null;
  try {
    return await readPastAdmission(async () => {
      const agentIds = (typeof target === "string"
        ? await sessionAgentIds({ sessionId: target, backend, requestBackend }) ?? []
        : [target.id]).filter(isDureDomainIdV1);
      return await recordedSendDelivery({ agentIds, backend, requestBackend });
    }, { pause });
  } catch (error) {
    if (error?.code === "dure_send_delivery_unreadable") throw error;
    const refused = backendRefusalCode(error);
    throw unreadable(refused ? `its backend refused the read (${refused})`
      : `its backend did not answer (${error?.code ?? error?.message ?? "request_failed"})`, error);
  }
}
