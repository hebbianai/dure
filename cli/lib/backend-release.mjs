import { BackendProfileError, loadBackendProfiles } from "./backend-profiles.mjs";
import { resolveBackendSshReferencesFromEnvironment } from "./backend-ssh-references.mjs";
import {
  backendReleaseCurrency,
  backendReleaseSentence,
  isBackendRelease,
  rememberBackendRelease,
  rememberedBackendRelease,
} from "./backend-release-record.mjs";
import { backendRefusalCode, parseWaitsForPrevious } from "./backend-transport-error.mjs";
import { BackendTransportError, performBackendProfileRequest } from "./backend-transport.mjs";

export { backendReleaseCurrency, isBackendRelease };

// Whether a backend runs an older Dure release than this client. A backend
// updates independently of the machines that use it, and one that missed a
// release keeps that release's bugs whatever version the client runs (#1133).
// The control-plane build id cannot tell releases apart (it changes only with
// the protocol), so the backend reports its release itself.

const BACKEND_RELEASE_OPERATION = "backend.release";
export const BACKEND_UPDATE_GUIDE =
  "https://docs.dureai.dev/en/cli-and-automation#update-a-backend";

const UNKNOWN = Object.freeze({ state: "unknown" });
export const NO_TROUBLES = Object.freeze({
  waits: null,
  openFilesLow: null,
  logOff: false,
  failingLoops: Object.freeze([]),
});

const LOOP_NAME_PATTERN = /^[a-z0-9_]{1,64}$/;
const CODE_PLACE_PATTERN = /^[A-Za-z0-9._-]+(?:\/[A-Za-z0-9._-]+)*:\d+$/;
const MAX_FAILING_LOOPS = 64;
const MAX_CODE_PLACE_CHARS = 200;

function safeCodePlace(value) {
  if (typeof value !== "string" || value.length === 0 || value.length > MAX_CODE_PLACE_CHARS) {
    return null;
  }
  if (!CODE_PLACE_PATTERN.test(value)) return null;
  const pathPart = value.slice(0, value.lastIndexOf(":"));
  return pathPart.split("/").some((segment) => segment === "." || segment === "..") ? null : value;
}

/** Validated failing background loops from `backend.release` troubles. */
export function parseFailingLoops(value) {
  if (!Array.isArray(value)) return [];
  const seen = new Set();
  const parsed = [];
  for (const entry of value) {
    if (parsed.length >= MAX_FAILING_LOOPS) break;
    if (entry === null || typeof entry !== "object") continue;
    const loop = entry.loop;
    if (typeof loop !== "string" || !LOOP_NAME_PATTERN.test(loop) || seen.has(loop)) continue;
    seen.add(loop);
    parsed.push({
      loop,
      place: safeCodePlace(entry.place),
      sinceMs: Number.isSafeInteger(entry.sinceMs) && entry.sinceMs > 0 ? entry.sinceMs : null,
    });
  }
  return parsed;
}

/** One failing loop formatted for CLI diagnostics: `loop (file:line)` or `loop`. */
export function formatFailingLoop({ loop, place }) {
  return place ? `${loop} (${place})` : loop;
}

function releaseFromResponse(result) {
  return result !== null &&
    typeof result === "object" &&
    Object.keys(result).length === 2 &&
    result.schemaVersion === 1 &&
    isBackendRelease(result.version)
    ? result.version
    : null;
}

/** Whether a backend said it does not know `backend.release`: every backend
 * before the release report answers an unknown operation this way. */
function predatesReleaseReport(error) {
  return error instanceof BackendTransportError &&
    error.code === "backend_transport_remote_error" &&
    error.details?.code === "backend_operation_unsupported";
}

/** What `backend.release` is asked for its wait too, and for what else is wrong
 * with the backend. A backend from before the question refuses it. */
export const RELEASE_AND_WAIT = Object.freeze({
  operation: BACKEND_RELEASE_OPERATION, body: Object.freeze({ schemaVersion: 1, waitsForPrevious: true }),
});

/** Whether `error` is the refusal of a backend from before that question. */
export function predatesWaitReport(error) {
  return ["backend_release_invalid", "backend_operation_unsupported"].includes(backendRefusalCode(error));
}

const count = (value) => Number.isSafeInteger(value) && value >= 0;

/**
 * What the backend behind `profile` says a person has to know of it:
 * - `waits`: it waits for an older one to end, and so long that it matters
 *   (what `parseWaitsForPrevious` reads), or null;
 * - `openFilesLow`: the files it may hold open and the more that phones can
 *   need, or null;
 * - `logOff`: whether it can't write its log;
 * - `failingLoops`: background loops that keep panicking past their longest
 *   retry delay, each with its sanitized code location when known.
 * It answers that without authority, unlike most requests, so it is what a
 * status can ask. One from before a question, or that can't be asked, says
 * nothing of it.
 */
export async function observeBackendTroubles({
  profile, transportOptions = {}, deadlineMs, request = performBackendProfileRequest,
}) {
  try {
    const { result } = await request(
      profile,
      RELEASE_AND_WAIT,
      { ...transportOptions, deadlineMs },
    );
    const { limit, needed } = result?.openFilesLow ?? {};
    return {
      waits: result?.waitsForPrevious?.long === true ? parseWaitsForPrevious(result.waitsForPrevious) : null,
      openFilesLow: count(limit) && count(needed) ? { limit, needed } : null,
      logOff: result?.logOff === true,
      failingLoops: parseFailingLoops(result?.failingLoops),
    };
  } catch {
    return NO_TROUBLES;
  }
}

/**
 * What the backend behind `profile` says about its release: `reported` with
 * its version, `unreported` when it predates the report, or `unknown` when it
 * could not be asked. Never throws; the caller's own request reports why a
 * backend is unreachable.
 *
 * The request does not require `backend.release.v1`: a profile may declare
 * only the capabilities its own requests need, and the backend's answer to the
 * operation already says whether it knows it.
 *
 * A read-only check passes `remember: false`: it still takes what an earlier
 * observation of this generation cached, and writes nothing.
 */
export async function observeBackendRelease({
  profile,
  transportOptions = {},
  deadlineMs,
  environment = process.env,
  request = performBackendProfileRequest,
  remember = true,
}) {
  if (typeof profile?.id !== "string" || typeof profile.expected?.generation !== "string") {
    return UNKNOWN;
  }
  const cached = rememberedBackendRelease(profile, environment);
  if (cached) return cached;
  let observation;
  try {
    const response = await request(
      profile,
      { operation: BACKEND_RELEASE_OPERATION, body: { schemaVersion: 1 } },
      { ...transportOptions, ...(deadlineMs === undefined ? {} : { deadlineMs }) },
    );
    const version = releaseFromResponse(response?.result);
    if (version === null || response.backend?.generation !== profile.expected.generation) {
      return UNKNOWN;
    }
    observation = { state: "reported", version };
  } catch (error) {
    if (!predatesReleaseReport(error)) return UNKNOWN;
    observation = { state: "unreported" };
  }
  if (remember) rememberBackendRelease(profile, observation, environment);
  return observation;
}

/** One line naming both releases and where the update steps are; null unless
 * the backend is older than this client. */
export function backendReleaseNotice(profileId, currency) {
  return currency?.state === "older"
    ? `${backendReleaseSentence(profileId, currency)}. Update it: ${BACKEND_UPDATE_GUIDE}`
    : null;
}

function configuredProfiles(environment) {
  try {
    return loadBackendProfiles({ environment }).profiles;
  } catch (error) {
    if (error instanceof BackendProfileError && error.code === "backend_profiles_config_missing") {
      return [];
    }
    throw error;
  }
}

/** `dure doctor`'s check that every configured backend runs at least this
 * client's release. A backend that cannot be reached is not this check's
 * finding; the listing and `dure profiles test` report it. */
export async function backendReleaseDependency({
  clientVersion,
  environment = process.env,
  loadProfiles = () => configuredProfiles(environment),
  transportOptions = {
    resolveSshReferences: (references) =>
      resolveBackendSshReferencesFromEnvironment(references, environment),
  },
  deadlineMs = 5_000,
  observe = observeBackendRelease,
}) {
  const dependency = {
    id: "backend-releases",
    label: "backend releases",
    guidance: `Update each older backend: ${BACKEND_UPDATE_GUIDE}`,
  };
  let profiles;
  try {
    profiles = loadProfiles();
  } catch (error) {
    return {
      ...dependency,
      ok: false,
      state: "unknown",
      guidance: `Backend profiles could not be read: ${error?.code ?? "unreadable"}.`,
      details: [],
    };
  }
  const details = await Promise.all(profiles.map(async (profile) => {
    const currency = backendReleaseCurrency(
      await observe({ profile, transportOptions, deadlineMs, environment }),
      clientVersion,
    );
    return {
      profileId: profile.id,
      ...currency,
      summary: currency.state === "older" ? `${backendReleaseSentence(profile.id, currency)}.` : null,
    };
  }));
  const older = details.some((detail) => detail.state === "older");
  return { ...dependency, ok: !older, state: older ? "outdated" : "current", details };
}

/** `dure doctor`'s check that no configured backend has background loops
 * repeatedly panicking past their longest retry delay (#5641). */
export async function backendLoopsDependency({
  environment = process.env,
  loadProfiles = () => configuredProfiles(environment),
  transportOptions = {
    environment,
    resolveSshReferences: (references) =>
      resolveBackendSshReferencesFromEnvironment(references, environment),
  },
  deadlineMs = 5_000,
  observeTroubles = observeBackendTroubles,
} = {}) {
  const dependency = {
    id: "backend-loops",
    label: "backend background loops",
    guidance: "Restart the affected backend or report the error in Dure. Run `dure backend status` for details.",
  };
  let profiles;
  try {
    profiles = loadProfiles();
  } catch (error) {
    return {
      ...dependency,
      ok: false,
      state: "unknown",
      guidance: `Backend profiles could not be read: ${error?.code ?? "unreadable"}.`,
      details: [],
    };
  }
  const checked = await Promise.all(profiles.map(async (profile) => {
    const { failingLoops = [] } = (await observeTroubles({ profile, transportOptions, deadlineMs })) ?? {};
    return failingLoops.length > 0
      ? {
          profileId: profile.id,
          failingLoops,
          summary: `${profile.id}: ${failingLoops.map(formatFailingLoop).join(", ")}`,
        }
      : null;
  }));
  const details = checked.filter(Boolean);
  return {
    ...dependency,
    ok: details.length === 0,
    state: details.length === 0 ? "current" : "degraded",
    details,
  };
}

/** `dure doctor`'s backend release and background-loop checks run together so
 * unreachable profiles do not double doctor's wait. */
export async function backendDoctorDependencies({ clientVersion, environment = process.env, deadlineMs = 5_000 } = {}) {
  return Promise.all([
    backendReleaseDependency({ clientVersion, environment, deadlineMs }),
    backendLoopsDependency({ environment, deadlineMs }),
  ]);
}
