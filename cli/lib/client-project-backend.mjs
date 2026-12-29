import { createHash } from "node:crypto";
import { basename } from "node:path";
import { backendHostLinksOrNone } from "./backend-host-links.mjs";
import {
  backendProfileAddCommand, backendProfilesForSshHost, loadBackendProfiles, selectBackendProfile,
} from "./backend-profiles.mjs";
import { resolveBackendSshReferencesFromEnvironment } from "./backend-ssh-references.mjs";
import { backendRefusalCode, validTransportToken } from "./backend-transport-error.mjs";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { isDureSlugV1 } from "./contracts/protocol-identity.mjs";
import { boundedText } from "./contracts/wire-validation.mjs";
import { validProjectPath } from "./project-contract.mjs";
import { projectRootRefusal } from "./project-root-refusal.mjs";

function shellWord(value) {
  return `'${value.replaceAll("'", "'\\''")}'`;
}

const REQUEST_OPTIONS = Object.freeze({ deadlineMs: 2500, maxResponseBytes: 16 * 1024 });

/** What `dure client project add` does with the backend, for its help. */
export const CLIENT_PROJECT_BACKEND_HELP = `The receipt includes the canonical backend project ID or a projects register command.
A local folder uses the local backend. An SSH folder uses the one backend profile that reaches
that host (same host, port and user, as profiles add or backend install pin it), from here.
--register-backend also registers an unregistered folder on that backend in the same step
(projects.register under a path-derived ID), so dure run --path works right away.
It is opt-in because it writes a durable backend project; without it the app registration
leaves the backend untouched and the receipt prints the register command. When requested
but not performed, backendProject.registration is "failed" with a reason and the exit code is 1.
For an SSH project with no such profile, or several, run the printed registration command on
the owning host, or run the printed dure profiles add command to use a Dure backend running there.`;

/** A display name the backend's `projects.register` accepts: non-empty,
 *  at most 256 UTF-8 bytes, no control characters. Anything else is `null`
 *  so the caller can fall back rather than send a rejected registration. */
function registrableDisplayName(value) {
  if (typeof value !== "string") return null;
  const trimmed = value.trim();
  return boundedText(trimmed, 256) ? trimmed : null;
}

async function resolveBackendProject(request, profile, path) {
  const response = await request(profile, {
    operation: "projects.resolve", requiredCapabilities: ["projects.resolve"],
    body: { schemaVersion: 1, path },
  });
  const result = response.result;
  if (result?.schemaVersion !== 1 ||
      !(result.project === null && result.root === null || isDureSlugV1(result.project?.id) && validProjectPath(result.root))) {
    return { error: "backend_projects_payload_invalid" };
  }
  return result.project === null ? { project: null, root: null } : { project: { id: result.project.id }, root: result.root };
}

function registeredGuidance(backendProfileId, projectId, root, registration) {
  return {
    state: "registered", backendProfileId, executionHost: "local",
    projectId, root, registration,
    scheduleArguments: ["--project", projectId, "--backend", backendProfileId],
  };
}

/** This computer's `local` backend, never the environment's default. */
function localBackendProfile(loadProfiles, environment) {
  const { profile } = selectBackendProfile(loadProfiles({ environment }), { explicitId: "local", environment });
  if (profile.transport.kind !== "local") throw Object.assign(new Error("local profile is not local"), { code: "local_profile_target_mismatch" });
  return profile;
}

/** The backend profiles that reach an app SSH host from here; none when the
 * app cannot say where that host is or there is no profile catalog. */
async function sshHostBackendProfiles(hostId, { environment, loadProfiles, loadLinks, lookupHost }) {
  try {
    const host = await lookupHost(hostId);
    if (!host) return [];
    return backendProfilesForSshHost(loadProfiles({ environment }), host, loadLinks({ environment }));
  } catch {
    return [];
  }
}

/** Why an SSH folder's commands run on its owning host: no profile reaches it
 * (the receipt offers the command that creates one), or several do, so none
 * is chosen (the receipt names them). */
function owningHostGuidance(hostId, reaching) {
  if (reaching.length > 1) {
    return { reason: "ssh_host_backend_profiles_ambiguous", matchingProfileIds: reaching.map(({ id }) => id) };
  }
  const profileAddCommand = backendProfileAddCommand(hostId);
  return { reason: "run_registration_on_owning_ssh_host", ...(profileAddCommand === undefined ? {} : { profileAddCommand }) };
}

/** Backend discovery after the app's registration owner succeeds, and —
 * only when `registerBackend` is requested — the one write that makes the
 * folder usable by `dure run` and `dure schedule`: `projects.register` under
 * a path-derived ID. Without the request this is read-only. It never
 * activates or replaces a backend and never interprets app IDs as backend
 * IDs. A local folder uses this computer's `local` backend. A folder on an
 * app SSH host uses the one backend profile that reaches that host's SSH
 * destination (`lookupHost` reads it from the app); with none, or several,
 * the receipt gives a command for the owning host instead of registering.
 *
 * `registration` says what happened to the backend project:
 * - `existing`: already registered; nothing was written.
 * - `created`: registered by this call (`registerBackend` only).
 * - `not_requested`: unregistered or unchecked, and no write was asked for.
 * - `failed`: `registerBackend` was asked for but not performed; `reason`
 *   names the cause and `registerCommand` remains the manual path.
 */
export async function clientProjectBackendGuidance(registration, {
  environment = process.env,
  requestBackend = performBackendProfileRequest,
  loadProfiles = loadBackendProfiles,
  loadLinks = backendHostLinksOrNone,
  lookupHost = async () => null,
  registerBackend = false,
} = {}) {
  const { project, hostId } = registration;
  const pending = registerBackend ? "failed" : "not_requested";
  if (!validProjectPath(project?.path)) return { state: "unavailable", reason: "project_path_invalid", registration: pending };
  const suggestedId = `project-${createHash("sha256").update(project.path).digest("hex").slice(0, 12)}`;
  const reaching = hostId === "local" ? [] : await sshHostBackendProfiles(hostId, { environment, loadProfiles, loadLinks, lookupHost });
  const sshProfile = reaching.length === 1 ? reaching[0] : undefined;
  const backendProfileId = sshProfile?.id ?? "local";
  const guidance = {
    state: "unavailable", backendProfileId,
    registerCommand: `dure projects register ${suggestedId} --path ${shellWord(project.path)} --backend ${backendProfileId}`,
    executionHost: hostId === "local" || sshProfile ? "local" : hostId, registration: pending,
  };
  if (guidance.executionHost !== "local") return { ...guidance, ...owningHostGuidance(hostId, reaching) };
  const transportOptions = {
    ...REQUEST_OPTIONS,
    resolveSshReferences: (references) => resolveBackendSshReferencesFromEnvironment(references, environment),
  };
  const request = (profile, operation) => requestBackend(profile, operation, transportOptions);
  let state = "unavailable";
  try {
    const profile = sshProfile ?? localBackendProfile(loadProfiles, environment);
    const resolved = await resolveBackendProject(request, profile, project.path);
    if (resolved.error) return { ...guidance, reason: resolved.error };
    if (resolved.project) return registeredGuidance(backendProfileId, resolved.project.id, resolved.root, "existing");
    state = "unregistered";
    if (!registerBackend) return { ...guidance, state };
    const displayName = registrableDisplayName(project.name) ?? registrableDisplayName(basename(project.path)) ?? suggestedId;
    const response = await request(profile, {
      operation: "projects.register", requiredCapabilities: ["projects.register"],
      body: { schemaVersion: 1, projectId: suggestedId, displayName, root: project.path },
    });
    if (response.result?.schemaVersion !== 1 || response.result.project?.id !== suggestedId) {
      return { ...guidance, state, reason: "backend_projects_payload_invalid" };
    }
    // Re-read so `root` is the backend's canonical answer; the registration
    // itself already succeeded, so a failed re-read falls back to what was sent.
    const confirmed = await resolveBackendProject(request, profile, project.path).catch(() => ({ project: null }));
    return confirmed.project
      ? registeredGuidance(backendProfileId, confirmed.project.id, confirmed.root, "created")
      : registeredGuidance(backendProfileId, suggestedId, project.path, "created");
  } catch (error) {
    const remoteCode = backendRefusalCode(error) ??
      (error?.code === "backend_transport_remote_error" && validTransportToken(error?.details?.code)
        ? error.details.code
        : undefined);
    const reason = remoteCode ?? (typeof error?.code === "string" ? error.code : "backend_unavailable");
    const refusal = projectRootRefusal(remoteCode, error?.details?.otherAccount);
    return {
      ...guidance,
      state,
      reason,
      ...(refusal ? { message: refusal.message } : {}),
    };
  }
}

export function formatClientProjectBackendGuidance(backend) {
  if (!backend) return "";
  if (backend.state === "registered") {
    const heading = backend.registration === "created" ? "Backend project registered" : "Backend project";
    return `\n${heading}: ${backend.projectId} (root: ${backend.root})\nFor dure run and schedules: ${backend.scheduleArguments.join(" ")}`;
  }
  if (!backend.registerCommand) return "\nBackend project could not be resolved; inspect dure projects list --backend local.";
  const backendFlag = `--backend ${backend.backendProfileId}`;
  const location = backend.executionHost === "local" ? "this host" : `SSH host ${backend.executionHost}`;
  const status = backend.registration === "failed"
    ? `Backend registration was requested but not performed (${backend.reason ?? "unknown"}).`
    : backend.state === "unregistered"
      ? "Backend project is not registered."
      : `Backend registration could not be checked; inspect dure projects list ${backendFlag} on ${location} first.`;
  const advice = typeof backend.message === "string" && backend.message ? `\n${backend.message}` : "";
  const hint = backend.registration === "not_requested" && backend.state === "unregistered"
    ? "\nOr rerun client project add with --register-backend to do both in one step."
    : "";
  const profile = backend.matchingProfileIds
    ? `\nBackend profiles ${backend.matchingProfileIds.join(", ")} all reach this SSH host, so none was used; check them with dure profiles test ID, then register from here with --backend ID.`
    : backend.profileAddCommand
      ? `\nTo use this SSH host as a backend from here, create its backend profile:\n  ${backend.profileAddCommand}`
      : "";
  return `\n${status}${advice}\nOn ${location}, register the folder for dure run and schedules:\n  ${backend.registerCommand}${hint}\nUse the project with dure run --project PROJECT ${backendFlag} or dure schedule create --project PROJECT ${backendFlag} on ${location}.${profile}`;
}
