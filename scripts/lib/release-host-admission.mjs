import {
  DEFAULT_HOST_RESOURCE_POLICY,
  waitForHostResources,
} from "./host-resource-admission.mjs";

/** The load limit the release's DMG step waits for before each Finder layout
 * attempt.
 *
 * Threshold evidence (hebbianai/dure#308, release run 41195693547 on the
 * 16-core signing host): DMG packaging succeeded at a one-minute load average
 * of about 155 (under 10 per logical core) and failed at 400–935 (25–58 per
 * core) while the host swapped heavily. 16 per core (256 on that host) sits
 * between the two observations with margin on the healthy side, and it is the
 * ceiling the shared host resource policy already accepts. The limit is per
 * logical core so hosted runners with 3–4 cores are judged by the same rule.
 */
export const RELEASE_HOST_MAX_LOAD_PER_CORE = 16;

function releaseLoadLimit(maxLoadPerCore) {
  if (!Number.isFinite(maxLoadPerCore) || maxLoadPerCore <= 0) {
    throw new Error(
      "release_host_load_limit_invalid: the load limit must be a positive number of one-minute load per logical core",
    );
  }
  return maxLoadPerCore;
}

/** The shared host-resource policy evaluated at the release load limit. Only
 * critical memory pressure blocks release work. */
export function releaseHostResourcePolicy(maxLoadPerCore = RELEASE_HOST_MAX_LOAD_PER_CORE) {
  return Object.freeze({
    ...DEFAULT_HOST_RESOURCE_POLICY,
    enabled: true,
    maxLoadPerCore: releaseLoadLimit(maxLoadPerCore),
    memoryPressureCeiling: "warning",
  });
}

/** Wait up to maxWaitMs for the release load limit. Resolves true once the
 * host is under it and false when the wait ends first; it never stops work. */
export async function waitForReleaseHost({
  label,
  maxWaitMs,
  maxLoadPerCore = RELEASE_HOST_MAX_LOAD_PER_CORE,
  log,
  waitForHost = waitForHostResources,
}) {
  const policy = releaseHostResourcePolicy(maxLoadPerCore);
  const report = (receipt) => {
    const observed = receipt.observation ?? {};
    const load = Number.isFinite(observed.loadPerCore) ? observed.loadPerCore.toFixed(1) : "unknown";
    log(`host ${receipt.state}: one-minute load per core ${load} (limit ${maxLoadPerCore}), memory pressure ${observed.memoryPressure ?? "unknown"}${receipt.reasonCodes?.length ? ` [${receipt.reasonCodes.join(", ")}]` : ""}`);
  };
  try {
    await waitForHost({
      policyPath: "release-host-admission",
      readPolicy: () => policy,
      maxWaitMs,
      label,
      report,
    });
    return true;
  } catch (error) {
    log(`host still busy after ${Math.round(maxWaitMs / 1000)}s (${error.message})`);
    return false;
  }
}
