/**
 * How `dure send` reaches an Agent, chosen by whoever starts its Run
 * (`dure run --send-delivery inbox`) and recorded on the backend's Run record,
 * which is the only owner. Nothing changes it after the Run starts. An Agent
 * whose Runs record none takes terminal input as before.
 *
 * inbox: only the durable inbox. `dure send` opens a tracked message, refuses
 * options that exist only for terminal input and never falls back to it.
 */
import { setTimeout as sleep } from "node:timers/promises";
import { askingAgain, readPastBackendSwitch, refusedForNow } from "./backend-admission.mjs";
import { backendRefusalCode } from "./backend-transport-error.mjs";
import { AGENT_SPAWN_SEND_DELIVERIES, AGENT_SPAWN_SEND_DELIVERY_CAPABILITY } from "./agent-spawn-query.mjs";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { isDureDomainIdV1 } from "./contracts/protocol-identity.mjs";
import { BACKEND_UPDATE_GUIDE, backendReleaseCurrency, observeBackendRelease } from "./backend-release.mjs";
import { ORCHESTRATION_INTEGRATION_PROVIDERS } from "./orchestration-integration-target.mjs";
import { launchOrchestrationFirstRelease } from "./orchestration-launch-integration.mjs";
import { listRunRecords, sessionAgentIds } from "./run-agent-selection.mjs";
import { hasNoSendBackend, isSendBackendUnavailable, requireSendBackend } from "./send-backend-refusal.mjs";
import { supportsBatch, requestWakePolicy } from "./inbox-wake-policy.mjs";
import { SendFailure } from "./send-failure.mjs";

/** Whether the backend behind `profile` runs on Windows: a local one on a
 * Windows computer, or one behind a named pipe. A backend over SSH runs on
 * macOS or Linux, the only hosts Dure installs one on (backend-install-host),
 * whatever its endpoint. */
function backendOnWindows(profile, platform) {
  const transport = profile?.transport;
  return transport?.endpoint?.kind === "windows_named_pipe" || (transport?.kind === "local" && platform === "win32");
}

/**
 * Why a Run of `providerId` on `backend` can't take `sendDelivery`, or null.
 * The inbox is the provider's orchestration integration: without one, every
 * dure send to the Agent would be refused. A provider whose integration
 * arrives with each launch has it only where the host's Dure launcher
 * delivers it: on macOS or Linux, from a backend whose release
 * (`backend.release`) is that launcher's first or later. Whether the host has
 * Dure's stable CLI, which agy's inbox server runs on, no backend says.
 */
export async function sendDeliveryUnsupported({
  providerId,
  sendDelivery,
  notifyBatchMs,
  backend,
  deadlineMs,
  platform = process.platform,
  observeRelease = observeBackendRelease,
}) {
  if (sendDelivery === undefined && notifyBatchMs === undefined) return null;
  const refuse = (message) => ({ code: "run_send_delivery_unsupported", message: notifyBatchMs === undefined
    ? `${message} Nothing was started.`
    : `--notify-batch needs a durable inbox, which ${providerId} cannot use on this backend.` });
  if (!ORCHESTRATION_INTEGRATION_PROVIDERS.includes(providerId)) {
    return refuse(
      `--send-delivery ${sendDelivery} needs a provider with Dure's durable inbox ` +
        `(--provider ${ORCHESTRATION_INTEGRATION_PROVIDERS.join(", ")}). ${providerId} has none, so dure send ` +
        "could never reach this agent. Start it without --send-delivery, or with one of those providers.",
    );
  }
  const firstRelease = launchOrchestrationFirstRelease(providerId);
  if (!firstRelease || !backend?.profile) return null;
  const profileId = backend.profile.id;
  const needs = `--send-delivery ${sendDelivery} with ${providerId} needs the inbox Dure's ${providerId} launcher opens`;
  if (backendOnWindows(backend.profile, platform)) {
    return refuse(
      `${needs}, which runs only on a macOS or Linux host. Backend ${profileId} runs on Windows. ` +
        "Start it without --send-delivery, or on a macOS or Linux backend.",
    );
  }
  const currency = backendReleaseCurrency(
    await observeRelease({ profile: backend.profile, transportOptions: backend.transportOptions, deadlineMs }),
    firstRelease,
  );
  if (currency.state !== "current") {
    const release = currency.state === "unknown"
      ? `Dure could not read which release backend ${profileId} runs.`
      : `Backend ${profileId} runs ${currency.version === null ? "a release too old to report its version" : `Dure ${currency.version}`}.`;
    return refuse(
      `${needs}, which a backend on Dure ${firstRelease} or later has. ${release} ` +
        `Update Dure on that host (${BACKEND_UPDATE_GUIDE}), or start it without --send-delivery.`,
    );
  }
  return null;
}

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
 * while the backend is busy or switching generations, re-picking the current
 * backend through `pickBackend` when its generation was replaced
 * (backend-admission.mjs). Past those tries, while the backend refuses it for
 * now, as while it starts, it is asked again one request at a time until the
 * send's deadline, each given what is left of it (askingAgain, #3099). `pause`
 * waits between those tries. */
export async function sendTargetDelivery({
  target, backend, pickBackend, onBackend, requestBackend = performBackendProfileRequest, pause,
}) {
  // No Run on a backend this machine does not have recorded a choice.
  if (hasNoSendBackend(backend)) return null;
  requireSendBackend(backend);
  if (!supportsBatch(backend) && !backend.profile.expected?.capabilities?.includes(AGENT_SPAWN_SEND_DELIVERY_CAPABILITY)) return null;
  let current = backend;
  const trackBackend = (next) => {
    current = next;
    onBackend?.(next);
  };
  const read = async (within) => {
    if (hasNoSendBackend(within)) return null;
    requireSendBackend(within);
    if (!supportsBatch(within) && !within.profile.expected?.capabilities?.includes(AGENT_SPAWN_SEND_DELIVERY_CAPABILITY)) return null;
    const agentIds = (typeof target === "string"
      ? await sessionAgentIds({ sessionId: target, backend: within, requestBackend }) ?? []
      : [target.id]).filter(isDureDomainIdV1);
    if (supportsBatch(within) && !target.chat) {
      for (const agentId of agentIds) {
        const { wakePolicy } = await requestWakePolicy({ backend: within, requestBackend, agentId });
        if (wakePolicy.batchMs) return "inbox";
      }
    }
    return within.profile.expected.capabilities.includes(AGENT_SPAWN_SEND_DELIVERY_CAPABILITY)
      ? await recordedSendDelivery({ agentIds, backend: within, requestBackend }) : null;
  };
  const asking = askingAgain({ deadlineMs: backend.transportOptions?.deadlineMs ?? backend.profile?.deadlineMs });
  try {
    for (let attempt = 0; ; attempt += 1) {
      try {
        if (attempt === 0) {
          return await readPastBackendSwitch(read, {
            backend: current, pickBackend, onBackend: trackBackend, pause,
          });
        }
        const deadlineMs = Math.max(1, Math.floor(asking.remainingMs()));
        return await read({ ...current, transportOptions: { ...current.transportOptions, deadlineMs } });
      } catch (error) {
        // Without a deadline, the admission tries were all there is.
        const waitMs = refusedForNow(error) && asking.remainingMs() !== undefined
          ? asking.nextPauseMs(attempt, true) : null;
        if (waitMs === null) throw error;
        await (pause ?? sleep)(waitMs);
      }
    }
  } catch (error) {
    if (error?.code === "dure_send_delivery_unreadable") throw error;
    if (isSendBackendUnavailable(error)) throw error;
    const refused = backendRefusalCode(error);
    throw unreadable(refusedForNow(error) ? `its backend is busy or starting (${refused})`
      : refused ? `its backend refused the read (${refused})`
        : `its backend did not answer (${error?.code ?? error?.message ?? "request_failed"})`, error);
  }
}
