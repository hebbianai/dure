import { createHash } from "node:crypto";
import { BackendProfileError, loadBackendProfiles } from "./backend-profiles.mjs";
import { resolveBackendSshReferencesFromEnvironment } from "./backend-ssh-references.mjs";
import { BackendTransportError, performBackendProfileRequest } from "./backend-transport.mjs";
import { comparePackageVersions } from "./package-version.mjs";
import {
  dureCacheFile,
  readOwnerCacheJson,
  writeOwnerCacheJson,
} from "./owner-cache-file.mjs";

// Whether a backend runs an older Dure release than this client. A backend
// updates independently of the machines that use it, and one that missed a
// release keeps that release's bugs whatever version the client runs (#1133).
// The control-plane build id cannot tell releases apart (it changes only with
// the protocol), so the backend reports its release itself.

const BACKEND_RELEASE_OPERATION = "backend.release";
export const BACKEND_UPDATE_GUIDE =
  "https://docs.dureai.dev/en/cli-and-automation#update-a-backend";

const CACHE_NAMESPACE = "backend-release";
const CACHE_SCHEMA = "dure-backend-release-cache/v1";
const MAX_CACHE_BYTES = 4 * 1024;
const RELEASE_VERSION = /^(0|[1-9]\d{0,8})\.(0|[1-9]\d{0,8})\.(0|[1-9]\d{0,8})$/;
const UNKNOWN = Object.freeze({ state: "unknown" });

/** Whether `value` is a release as a backend reports it: `major.minor.patch`. */
export function isBackendRelease(value) {
  return typeof value === "string" && RELEASE_VERSION.test(value);
}

function cacheFile(profileId, environment) {
  const digest = createHash("sha256").update(profileId).digest("hex");
  return dureCacheFile(environment, CACHE_NAMESPACE, digest);
}

/** A backend's generation changes whenever it is replaced, so what one
 * generation said about its release stays true for that generation. */
function cachedObservation(profile, environment) {
  const entry = readOwnerCacheJson(cacheFile(profile.id, environment), MAX_CACHE_BYTES);
  if (
    entry?.schema !== CACHE_SCHEMA ||
    entry.profileId !== profile.id ||
    entry.generation !== profile.expected.generation
  ) {
    return null;
  }
  if (entry.state === "unreported") return { state: "unreported" };
  return entry.state === "reported" && RELEASE_VERSION.test(entry.version ?? "")
    ? { state: "reported", version: entry.version }
    : null;
}

function rememberObservation(profile, observation, environment) {
  try {
    writeOwnerCacheJson(
      cacheFile(profile.id, environment),
      {
        schema: CACHE_SCHEMA,
        profileId: profile.id,
        generation: profile.expected.generation,
        ...observation,
      },
      MAX_CACHE_BYTES,
    );
  } catch {
    // The cache only saves the next request.
  }
}

function releaseFromResponse(result) {
  return result !== null &&
    typeof result === "object" &&
    Object.keys(result).length === 2 &&
    result.schemaVersion === 1 &&
    typeof result.version === "string" &&
    RELEASE_VERSION.test(result.version)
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
  const cached = cachedObservation(profile, environment);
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
  if (remember) rememberObservation(profile, observation, environment);
  return observation;
}

/** `older` when the backend runs an older release than `clientVersion`; a
 * backend that does not report its release predates every client that asks. */
export function backendReleaseCurrency(observation, clientVersion) {
  const client = RELEASE_VERSION.test(clientVersion ?? "") ? clientVersion : null;
  if (client === null) return { state: "unknown", version: null, clientVersion: null };
  if (observation?.state === "unreported") {
    return { state: "older", version: null, clientVersion: client };
  }
  if (observation?.state !== "reported") {
    return { state: "unknown", version: null, clientVersion: client };
  }
  const order = comparePackageVersions(observation.version, client);
  return {
    state: order === null ? "unknown" : order < 0 ? "older" : "current",
    version: observation.version,
    clientVersion: client,
  };
}

function olderRelease(profileId, currency) {
  const release = currency.version === null
    ? "a Dure release older than this client's (it does not report its version)"
    : `Dure ${currency.version}`;
  return `Backend ${profileId} runs ${release}; this client is ${currency.clientVersion}.`;
}

/** One line naming both releases and where the update steps are; null unless
 * the backend is older than this client. */
export function backendReleaseNotice(profileId, currency) {
  return currency?.state === "older"
    ? `${olderRelease(profileId, currency)} Update it: ${BACKEND_UPDATE_GUIDE}`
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
      summary: currency.state === "older" ? olderRelease(profile.id, currency) : null,
    };
  }));
  const older = details.some((detail) => detail.state === "older");
  return { ...dependency, ok: !older, state: older ? "outdated" : "current", details };
}
