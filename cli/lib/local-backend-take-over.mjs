/**
 * What the CLI asks a local service that took another's place
 * (local-backend.mjs): whether it takes changes yet, or still waits.
 */
import { existsSync } from "node:fs";
import { join } from "node:path";
import { predatesWaitReport, RELEASE_AND_WAIT } from "./backend-release.mjs";
import { BackendTransportError, performBackendProfileRequest } from "./backend-transport.mjs";
import { LocalBackendError } from "./local-backend-error.mjs";
import { profileForDescriptor } from "./local-backend-profile.mjs";
import { SERVICE_ANSWER_MS, SERVICE_POLL_MS, wait } from "./local-backend-service-wait.mjs";

/** How long an activation waits until the service it activated takes changes.
 * A replaced one usually stops within seconds. */
const TAKE_OVER_TIMEOUT_MS = 15_000;

function askWhetherItWaits(descriptor, environment) {
  return performBackendProfileRequest(profileForDescriptor(descriptor, []), RELEASE_AND_WAIT, { deadlineMs: SERVICE_ANSWER_MS, environment });
}

/** Returns once the service of `descriptor` takes changes: it finishes its
 * replacement by itself, and answers without authority whether it still waits. */
export async function untilTakenOver(descriptor, environment) {
  const deadline = Date.now() + TAKE_OVER_TIMEOUT_MS;
  let waits = false;
  do {
    try {
      const { result } = await askWhetherItWaits(descriptor, environment);
      if (result?.waitsForPrevious === null) return;
      waits = Boolean(result?.waitsForPrevious);
      // It waited so long already that a few seconds more change nothing.
      if (result?.waitsForPrevious?.long) break;
    } catch (error) {
      if (!(error instanceof BackendTransportError)) throw error;
      // `waitsForACli` already told one that still waits.
      if (predatesWaitReport(error)) return;
      // It may be busy or only slow. Nothing it didn't say blames the older one.
      waits = false;
    }
    await wait(SERVICE_POLL_MS);
  } while (Date.now() < deadline);
  throw new LocalBackendError("recovering", { previousRunning: waits });
}

/** Whether the service waits for a CLI to finish the update that put it in its
 * place, as one of 0.2.147 and older does while that update's intent is there.
 * No CLI does that any more, so this one's own service takes its place, and
 * finishes both. */
export async function waitsForACli(descriptor, root, environment) {
  const source = descriptor.activationSourceGeneration;
  if (!source || !existsSync(join(root, "backend", "replacement-intents", `${source}.json`))) return false;
  try {
    await askWhetherItWaits(descriptor, environment);
    return false;
  } catch (error) {
    return predatesWaitReport(error);
  }
}
