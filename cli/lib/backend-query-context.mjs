/**
 * The backend a CLI request goes to: a profile from this host's catalog, and
 * the SSH references this environment resolves for it. Commands that need a
 * backend take one of these, or resolve it here themselves.
 */
import { fileURLToPath } from "node:url";
import { APP_BACKEND_ID } from "./app-control-location.mjs";
import { agentPlacement } from "./client-registry.mjs";

const CLI_SCRIPT_PATH = fileURLToPath(new URL("../dure.mjs", import.meta.url));

async function recordedSelection(explicitId) {
  const { loadBackendProfiles, selectBackendProfile } = await import("./backend-profiles.mjs");
  const { readPastSwitch } = await import("./local-backend-profile.mjs");
  return readPastSwitch(() => selectBackendProfile(loadBackendProfiles(), { explicitId }));
}

/** The profile `--backend` names, or the one this environment selects. A
 * profile that can't be selected comes back as `{ error }`. With
 * `takesChanges`, a managed local backend is returned once it takes changes.
 * `recordedOnly` reads the catalog without starting or updating that service. */
export async function backendProfileQueryContext(opts, { takesChanges = false, recordedOnly = false } = {}) {
  try {
    const { selectBackendProfileForRequest } = await import("./local-backend.mjs");
    const { resolveBackendSshReferencesFromEnvironment } = await import("./backend-ssh-references.mjs");
    const explicitId = opts.backendSpecified ? opts.backend : undefined;
    const selection = recordedOnly
      ? await recordedSelection(explicitId)
      : await selectBackendProfileForRequest({ cliScriptPath: CLI_SCRIPT_PATH, explicitId, takesChanges });
    return {
      profile: selection.profile,
      transportOptions: {
        resolveSshReferences: (references) =>
          resolveBackendSshReferencesFromEnvironment(references),
      },
    };
  } catch (error) {
    return { error };
  }
}

/** The backend the app on this computer publishes to. */
export function appBackendContext() {
  return backendProfileQueryContext({ backendSpecified: true, backend: APP_BACKEND_ID });
}

/** The managed local backend as this machine's catalog records it, or null.
 * Reading it never starts, replaces or waits for the service, so a fact that
 * is only worth asking a running backend for is asked here. */
export async function recordedLocalBackend() {
  const { recordedManagedLocalProfile } = await import("./local-backend.mjs");
  const profile = recordedManagedLocalProfile();
  return profile && { profile, transportOptions: {} };
}

/** The backend that runs `agent` as this machine's catalog already records it,
 * or null: reading it never starts, replaces or waits for the local service. */
export async function recordedAgentBackend(agent) {
  const placed = agent && typeof agent === "object" ? agentPlacement(agent) : undefined;
  if (!placed || placed === APP_BACKEND_ID) return recordedLocalBackend();
  try {
    const { loadBackendProfiles } = await import("./backend-profiles.mjs");
    const { resolveBackendSshReferencesFromEnvironment } = await import("./backend-ssh-references.mjs");
    const profile = loadBackendProfiles().profiles.find((entry) => entry.id === placed);
    if (!profile) return null;
    return {
      profile,
      transportOptions: {
        resolveSshReferences: (references) =>
          resolveBackendSshReferencesFromEnvironment(references),
      },
    };
  } catch {
    return null;
  }
}

/** The backend that runs an Agent of the app's Agent list: where the list
 * places it (an SSH Agent's host, a Chat agent's profile), else the app's. A
 * Session ID or name the list does not hold goes to the app's backend too. */
export function listedAgentBackend(agent) {
  const placed = agent && typeof agent === "object" ? agentPlacement(agent) : undefined;
  return backendProfileQueryContext({ backendSpecified: true, backend: placed ?? APP_BACKEND_ID });
}

/** Profile IDs recorded in this host's backend catalog, or `[]` when no
 * catalog is readable. Never starts, updates, or connects to any backend. */
export async function configuredBackendProfileIds(environment = process.env) {
  try {
    const { loadBackendProfiles } = await import("./backend-profiles.mjs");
    const homeDirectory = process.platform !== "win32" && environment?.HOME ? environment.HOME : undefined;
    return loadBackendProfiles({ environment, ...(homeDirectory ? { homeDirectory } : {}) })
      .profiles.map((profile) => profile.id);
  } catch {
    return [];
  }
}

const performRequest = async (...request) => (await import("./backend-transport.mjs")).performBackendProfileRequest(...request);

/** `requestBackend` with a command's own `deadlineMs` for each request, when
 * it has one, and until `signal`: a lookup before the command's own work must
 * end when that would. */
export const requestWithin = ({ deadlineMs, signal } = {}, requestBackend = performRequest) =>
  (profile, request, options) => requestBackend(profile, request,
    { ...options, ...(deadlineMs === undefined ? {} : { deadlineMs }), ...(signal ? { signal } : {}) });
