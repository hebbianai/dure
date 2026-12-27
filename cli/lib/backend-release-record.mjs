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

// The Dure release a backend runs, as far as this computer can tell without
// asking it, and how that stands against this client's own. The report of a
// refusal over a capability the backend lacks names it (#1995), so it costs no
// request. backend-release.mjs asks the backend and records the answer here.

const CLI_SCRIPT_PATH = fileURLToPath(new URL("../dure.mjs", import.meta.url));
const CACHE_NAMESPACE = "backend-release";
const CACHE_SCHEMA = "dure-backend-release-cache/v1";
const MAX_CACHE_BYTES = 4 * 1024;
const RELEASE_VERSION = /^(0|[1-9]\d{0,8})\.(0|[1-9]\d{0,8})\.(0|[1-9]\d{0,8})$/;

/** What replacing a backend does to the agents it runs, for whoever decides
 * whether to run the command now. Terminals and Chats run in processes of
 * their own, which the next backend finds again; a Chat keeps its turn and the
 * commands it started (#3099). */
export const BACKEND_REPLACEMENT_EFFECT =
  "its agents keep running, and Chats keep their turn and the commands they started";

/** The first release whose backend leaves its Chats' providers running on its
 * way out (#2467). An older one stops them, and their turns and commands end. */
const CHAT_HANDOVER_RELEASE = "0.2.147";

/** What can still end when a backend is replaced, after
 * [`BACKEND_REPLACEMENT_EFFECT`] (#3099). The next backend keeps a Chat it
 * can't reattach running for 15 minutes (`FAILED_ATTACH_KEEP` in
 * `managed_structured_runtime/launch_failures.rs`). Given `previousRelease`,
 * the release the host had, it names what that release ends when it is
 * replaced only if it is older than the handover. */
export function backendReplacementLimits(previousRelease) {
  const older = comparePackageVersions(previousRelease, CHAT_HANDOVER_RELEASE) === -1;
  return [
    "A Chat that can't be reattached keeps running for up to 15 minutes, then restarts: it loses the commands it started, though a script may run on by itself.",
    ...(previousRelease === undefined || older
      ? [`A backend older than ${CHAT_HANDOVER_RELEASE} ends its Chats' turns and the commands they started when it is replaced.`]
      : []),
  ];
}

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

/** What this computer knows of the release behind `profile`. Its own backend
 * was read for this command, so it runs the release it was installed from. An
 * SSH backend's was read when this computer pinned it, and another computer
 * may have updated that backend since. */
function knownRelease(profile, { environment = process.env, clientVersion = cliPackageVersion(CLI_SCRIPT_PATH) } = {}) {
  if (typeof profile?.id !== "string" || typeof profile.expected?.generation !== "string") {
    return { state: "unknown" };
  }
  const local = profile.transport?.kind === "local";
  const currency = backendReleaseCurrency(
    local ? installedBackendRelease(profile, environment) : rememberedBackendRelease(profile, environment),
    clientVersion,
  );
  if (currency.state === "unknown") return currency;
  if (local) {
    return {
      ...currency,
      sentence: backendReleaseSentence(profile.id, currency),
      command: `Run \`dure backend activate --backend ${profile.id}\` to start the current one (${BACKEND_REPLACEMENT_EFFECT})`,
    };
  }
  const pinned = currency.version === null ? "a Dure release too old to report its version" : `Dure ${currency.version}`;
  return {
    ...currency,
    sentence: `Backend ${profile.id} ran ${pinned} when this computer pinned it; this client is ${currency.clientVersion}`,
    command: `Run \`dure backend update ${profile.id}\` to update it (${BACKEND_REPLACEMENT_EFFECT}), or ` +
      `\`dure backend repin ${profile.id}\` if it was updated since`,
  };
}

/**
 * What the report of a refusal over a capability the backend lacks adds: the
 * backend's release and, when that is older than this client's, the command
 * that puts this client's there. Null when this computer doesn't know the
 * release. Without its last full stop, as a transport error's `nextStep` is.
 */
export function backendUpdateStep(profile, options) {
  const { state, sentence, command } = knownRelease(profile, options);
  if (state === "unknown") return null;
  return state === "older" ? `${sentence}. ${command}` : sentence;
}

/** The instruction for a command that words the refusal itself: the step for
 * an older backend, or how to update one that isn't known to be older. */
export function backendUpdateAdvice(profile, options) {
  const { state, sentence, command } = knownRelease(profile, options);
  return state === "older"
    ? `${sentence}. ${command}`
    : `Update Dure on that host, then run \`dure backend activate\` there (${BACKEND_REPLACEMENT_EFFECT})`;
}
