import { createHash } from "node:crypto";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { appHome } from "./backend-profiles.mjs";
import { readOwnerJson } from "./owner-record.mjs";
import {
  dureCacheFile,
  readOwnerCacheJson,
  writeOwnerCacheJson,
} from "./owner-cache-file.mjs";
import { comparePackageVersions } from "./package-version.mjs";
import { cliPackageVersion, installedRelease } from "./runtime-diagnostics.mjs";

// What this computer already knows of the Dure release a backend runs, read
// without asking the backend, and what that says next to this client's own.
// A refusal over a capability the backend lacks names it (#1995): some callers
// take that refusal as a normal answer and go on, so it must cost no request.
// backend-release.mjs asks the backend and records the answer here.

const CLI_SCRIPT_PATH = fileURLToPath(new URL("../dure.mjs", import.meta.url));
const CACHE_NAMESPACE = "backend-release";
const CACHE_SCHEMA = "dure-backend-release-cache/v1";
const MAX_CACHE_BYTES = 4 * 1024;
const RELEASE_VERSION = /^(0|[1-9]\d{0,8})\.(0|[1-9]\d{0,8})\.(0|[1-9]\d{0,8})$/;

/** Whether `value` is a release as a backend reports it: `major.minor.patch`. */
export function isBackendRelease(value) {
  return typeof value === "string" && RELEASE_VERSION.test(value);
}

function cacheFile(profileId, environment) {
  const digest = createHash("sha256").update(profileId).digest("hex");
  return dureCacheFile(environment, CACHE_NAMESPACE, digest);
}

/** What the backend `profile` pins last said about its release, or null. Its
 * generation changes whenever it is replaced, so what one generation said
 * stays true for that generation. */
export function rememberedBackendRelease(profile, environment) {
  const entry = readOwnerCacheJson(cacheFile(profile.id, environment), MAX_CACHE_BYTES);
  if (
    entry?.schema !== CACHE_SCHEMA ||
    entry.profileId !== profile.id ||
    entry.generation !== profile.expected.generation
  ) {
    return null;
  }
  if (entry.state === "unreported") return { state: "unreported" };
  return entry.state === "reported" && isBackendRelease(entry.version)
    ? { state: "reported", version: entry.version }
    : null;
}

export function rememberBackendRelease(profile, observation, environment) {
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

/** The release this computer's own backend was started from, when it still
 * serves the generation `profile` names, or null. */
function installedBackendRelease(profile, environment) {
  if (profile.transport?.kind !== "local") return null;
  const descriptor = readOwnerJson(join(appHome(environment), "backend", "control-plane.json"));
  if (descriptor?.generation !== profile.expected.generation) return null;
  const executablePath = descriptor.controlPlaneIdentity?.executablePath;
  const version = typeof executablePath === "string" ? installedRelease(executablePath) : null;
  return isBackendRelease(version) ? { state: "reported", version } : null;
}

/** `older` when the backend runs an older release than `clientVersion`; a
 * backend that does not report its release predates every client that asks. */
export function backendReleaseCurrency(observation, clientVersion) {
  const client = isBackendRelease(clientVersion) ? clientVersion : null;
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

/** Both releases, in one sentence. */
export function backendReleaseSentence(profileId, currency) {
  const release = currency.version === null
    ? "a Dure release older than this client's (it does not report its version)"
    : `Dure ${currency.version}`;
  return `Backend ${profileId} runs ${release}; this client is ${currency.clientVersion}`;
}

/**
 * What a refusal over a capability the backend lacks says next: the release
 * it runs and, when that is older than this client's, the command that puts
 * this client's there. Null when this computer doesn't know the release.
 * Without its last full stop, as a transport error's `nextStep` is.
 */
export function backendUpdateStep(
  profile,
  { environment = process.env, clientVersion = cliPackageVersion(CLI_SCRIPT_PATH) } = {},
) {
  if (typeof profile?.id !== "string" || typeof profile.expected?.generation !== "string") return null;
  const currency = backendReleaseCurrency(
    rememberedBackendRelease(profile, environment) ?? installedBackendRelease(profile, environment),
    clientVersion,
  );
  if (currency.state === "unknown") return null;
  const releases = backendReleaseSentence(profile.id, currency);
  if (currency.state !== "older") return releases;
  return profile.transport?.kind === "local"
    ? `${releases}. Run \`dure backend activate\` to start the current one`
    : `${releases}. Run \`dure backend update ${profile.id}\` to update it`;
}

/** `backendUpdateStep`, or how to update a backend whose release isn't known,
 * for a command that words the refusal itself. */
export const backendUpdateAdvice = (profile, options) =>
  backendUpdateStep(profile, options) ?? "Update Dure on that host, then run `dure backend activate` there";
