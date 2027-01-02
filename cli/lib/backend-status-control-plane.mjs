import { fileURLToPath } from "node:url";
import {
  BackendProfileError,
  loadBackendProfiles,
  projectBackendProfile,
  selectBackendProfile,
} from "./backend-profiles.mjs";
import { testBackendProfile } from "./backend-profile-preflight.mjs";
import {
  backendReleaseCurrency,
  backendReleaseNotice,
  formatFailingLoop,
  NO_TROUBLES,
  observeBackendRelease,
  observeBackendTroubles,
} from "./backend-release.mjs";
import { resolveBackendSshReferencesFromEnvironment } from "./backend-ssh-references.mjs";
import { waitsForPreviousSentence } from "./backend-transport-error.mjs";
import { BackendTransportError } from "./backend-transport.mjs";
import { cliPackageVersion } from "./runtime-diagnostics.mjs";

const CLI_SCRIPT_PATH = fileURLToPath(new URL("../dure.mjs", import.meta.url));

const CONTROL_PLANE_NOT_DEPLOYED_REASON =
  "control_plane_not_deployed";
/** A backend that answers but runs an older Dure release than this CLI: it
 * keeps that release's bugs, and misses what this CLI's commands need. */
const OLDER_RELEASE_REASON = "backend_release_older";

/** A backend that answers and can't change anything yet: an older one that it
 * replaced still runs. */
const WAITS_FOR_PREVIOUS_REASON = "backend_waits_for_previous";

/** A backend whose persistent background loop keeps panicking past its longest
 * retry delay (#5641). */
const FAILING_LOOP_REASON = "backend_loop_failing";

const OUTDATED_TRANSPORT_ERRORS = new Set([
  "backend_transport_backend_mismatch",
  "backend_transport_capability_missing",
  "backend_transport_generation_mismatch",
  "backend_transport_profile_capability_missing",
  "backend_transport_protocol_incompatible",
]);

function elapsedMs(started) {
  return Math.round(Number(process.hrtime.bigint() - started) / 1_000_000);
}

function typedError(code, message, source) {
  return { code, message, source };
}

function safeEndpoint(profile) {
  if (!profile) return null;
  const projected = projectBackendProfile(profile);
  return {
    transport: projected.transport.kind,
    kind: projected.transport.endpoint.kind,
    id: projected.transport.endpoint.id,
  };
}

function targetFor(profile) {
  if (!profile) {
    return { kind: "local", id: "local", transport: "local_process" };
  }
  return {
    kind: profile.transport.kind === "local" ? "local" : "remote",
    id: profile.id,
    transport:
      profile.transport.kind === "local" ? "local_process" : "ssh",
  };
}

function unavailableControlPlane({
  durationMs,
  error,
  observedAtMs,
  profile,
  reasonCode,
  state,
}) {
  return {
    state,
    reasonCode,
    identity: null,
    build: null,
    protocol: {
      negotiation: state === "outdated" ? "incompatible" : "unavailable",
      capabilities: [],
    },
    host: null,
    process: null,
    endpoint: safeEndpoint(profile),
    heartbeat: {
      state: "unknown",
      observedAtMs: null,
      ageMs: null,
    },
    release: null,
    openFilesLow: null,
    logOff: false,
    failingLoops: [],
    lastTypedError: error,
    observedAtMs,
    sourceAgeMs: 0,
    durationMs,
    target: targetFor(profile),
  };
}

/** How the release `profile`'s backend runs stands against this CLI's, by the
 * owner `dure ls` and `dure doctor` read it through, and what it says is wrong
 * with it; `unknown` and nothing when there is no time left to ask. Status is
 * a read-only check, so it caches nothing. */
async function releaseAndTroubles(profile, { clientVersion, deadlineMs, environment, observe, observeTroubles }) {
  if (deadlineMs < 1) {
    return { release: backendReleaseCurrency({ state: "unknown" }, clientVersion), ...NO_TROUBLES };
  }
  const asked = {
    profile,
    deadlineMs,
    transportOptions: {
      resolveSshReferences: (references) =>
        resolveBackendSshReferencesFromEnvironment(references, environment),
    },
  };
  const [observation, troubles] = await Promise.all([
    observe({ ...asked, environment, remember: false }),
    observeTroubles(asked),
  ]);
  return { release: backendReleaseCurrency(observation, clientVersion), ...troubles };
}

function failureObservation(error, profile, observedAtMs, durationMs) {
  if (error instanceof BackendProfileError) {
    const noDeployableProfile = new Set([
      "backend_profiles_config_missing",
      "backend_profiles_selection_missing",
      "backend_profiles_selection_not_found",
    ]).has(error.code);
    const reasonCode = noDeployableProfile
      ? CONTROL_PLANE_NOT_DEPLOYED_REASON
      : error.code;
    return unavailableControlPlane({
      durationMs,
      error: noDeployableProfile
        ? null
        : typedError(error.code, error.message, "backend_profile"),
      observedAtMs,
      profile,
      reasonCode,
      state: noDeployableProfile ? "absent" : "unreachable",
    });
  }
  if (error instanceof BackendTransportError) {
    const state = OUTDATED_TRANSPORT_ERRORS.has(error.code)
      ? "outdated"
      : error.code === "backend_transport_remote_error"
        ? "degraded"
        : "unreachable";
    return unavailableControlPlane({
      durationMs,
      error: typedError(error.code, error.message, "control_plane_transport"),
      observedAtMs,
      profile,
      reasonCode: error.code,
      state,
    });
  }
  return unavailableControlPlane({
    durationMs,
    error: typedError(
      "control_plane_observation_failed",
      "the selected control plane could not be observed",
      "control_plane_status",
    ),
    observedAtMs,
    profile,
    reasonCode: "control_plane_observation_failed",
    state: "unreachable",
  });
}

export async function inspectSelectedControlPlane({
  deadlineMs,
  environment = process.env,
  loadProfiles = loadBackendProfiles,
  now = Date.now,
  selectProfile = selectBackendProfile,
  testProfile = testBackendProfile,
  observeRelease = observeBackendRelease,
  observeTroubles = observeBackendTroubles,
  clientVersion = cliPackageVersion(CLI_SCRIPT_PATH),
} = {}) {
  const started = process.hrtime.bigint();
  const deadlineAt = Date.now() + deadlineMs;
  let profile;
  try {
    if (!Number.isSafeInteger(deadlineMs) || deadlineMs < 1) {
      throw new BackendTransportError("backend_transport_timeout");
    }
    const catalog = loadProfiles({ environment });
    const selection = selectProfile(catalog, { environment });
    profile = selection.profile;
    const report = await testProfile(selection, { deadlineMs, environment });
    const { release, waits, openFilesLow, logOff, failingLoops = [] } = await releaseAndTroubles(profile, {
      clientVersion,
      deadlineMs: deadlineAt - Date.now(),
      environment,
      observe: observeRelease,
      observeTroubles,
    });
    const older = release.state === "older";
    const degradedLoops = failingLoops.length > 0;
    const error = waits
      ? typedError(WAITS_FOR_PREVIOUS_REASON, waitsForPreviousSentence(profile, waits), "control_plane_replacement")
      : older
        ? typedError(OLDER_RELEASE_REASON, backendReleaseNotice(profile.id, release), "control_plane_release")
        : degradedLoops
          ? typedError(
              FAILING_LOOP_REASON,
              `Background work keeps failing: ${failingLoops.map(formatFailingLoop).join(", ")}`,
              "control_plane_background_loops",
            )
          : null;
    const observedAtMs = now();
    const endpoint = safeEndpoint(profile);
    return {
      state: waits ? "degraded" : older ? "outdated" : degradedLoops ? "degraded" : "ready",
      reasonCode: error?.code ?? null,
      identity: {
        backendId: report.backend.id,
        generation: report.backend.generation,
      },
      build: null,
      protocol: {
        negotiation: "accepted",
        version: { ...report.backend.protocol },
        capabilities: [...report.backend.capabilities],
      },
      host: null,
      process: null,
      endpoint,
      heartbeat: {
        state: "fresh",
        observedAtMs: report.backend.observedAtMs,
        ageMs: report.backend.sourceAgeMs,
      },
      release,
      openFilesLow,
      logOff,
      failingLoops,
      lastTypedError: error,
      observedAtMs,
      sourceAgeMs: Math.max(0, observedAtMs - report.backend.observedAtMs),
      durationMs: elapsedMs(started),
      target: targetFor(profile),
    };
  } catch (error) {
    const observedAtMs = now();
    return failureObservation(
      error,
      profile,
      observedAtMs,
      elapsedMs(started),
    );
  }
}

/** That the phones can need more open files than the backend may hold. It
 * raises its own limit as far as the account's hard limit lets it. */
export function openFilesLine({ target, openFilesLow }) {
  if (!openFilesLow) return [];
  const { limit, needed } = openFilesLow;
  const [account, computer] = target.kind === "remote"
    ? [`the account's hard limit on ${target.id}`, "that server"]
    : ["your account's hard limit", "this computer"];
  return [`  open files: the backend may hold ${limit} files open, and phones can need ${needed}, so their connections can fail. ` +
    `Raise ${account} (ulimit -Hn shows it) to at least ${needed}, then restart ${computer}`];
}

/** Where the backend's log is, or that it can't be written. */
export function logLine({ target, logOff }, backendLog) {
  if (!logOff) return backendLog ? [`  log: ${backendLog}`] : [];
  const file = backendLog ?? `backend/logs/backend.log in the Dure home on ${target.id}`;
  return [`  log: off, because the backend can't write ${file}. Check that the disk has room, and that ` +
    "logs is a folder and backend.log a file, both owned by the account the backend runs as and closed to others (chmod 700 logs, chmod 600 logs/backend.log)"];
}

/** Background loops that keep panicking past their longest retry delay. */
export function failingLoopsLine({ failingLoops }) {
  if (!Array.isArray(failingLoops) || failingLoops.length === 0) return [];
  return [`  failing loops: ${failingLoops.map(formatFailingLoop).join(", ")}`];
}
