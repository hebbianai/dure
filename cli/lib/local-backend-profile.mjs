/**
 * The profile this machine's catalog holds for its managed local backend:
 * what it says of a service (local-backend.mjs joins or starts that), whether
 * the catalog still says it, and reading both while the backend is switched.
 */
import { CONTROL_PLANE_CAPABILITIES } from "./control-plane-contract.mjs";

export const LOCAL_PROFILE_ID = "local";
export const LOCAL_BACKEND_ID = "dure-local";

/** The profile of the service `descriptor` names, held to `capabilities`. */
export function profileForDescriptor(descriptor, capabilities = CONTROL_PLANE_CAPABILITIES) {
  return {
    id: LOCAL_PROFILE_ID,
    default: true,
    transport: {
      kind: "local",
      endpoint: { kind: "unix_socket", path: descriptor.socketPath },
    },
    auth: { kind: "peer" },
    trust: { kind: "local_peer" },
    expected: {
      backendId: LOCAL_BACKEND_ID,
      generation: descriptor.generation,
      protocol: {
        minimum: { major: 1, minor: 0 },
        maximum: { major: 1, minor: 0 },
      },
      capabilities: [...capabilities],
    },
    deadlineMs: 185_000,
  };
}

/** The same for a service that answered as `backend`: what it serves of what
 * this client knows. Releases that add a capability keep the build, so an
 * older one of the build lacks it, as the running backend does until an app
 * update that installed this client activates its own (#2671). Only a command
 * that needs the capability is refused then, as with an SSH backend. */
export function servedProfile(descriptor, backend) {
  return profileForDescriptor(descriptor, CONTROL_PLANE_CAPABILITIES.filter((capability) =>
    backend.capabilities.includes(capability)));
}

/** Whether the catalog's `recorded` profile still says what `current` does. A
 * newer client may have recorded more of what the same service serves. */
export function recordsProfile(recorded, current) {
  return recorded.expected.generation === current.expected.generation &&
    current.expected.capabilities.every((capability) => recorded.expected.capabilities?.includes(capability));
}

// What another command that switches the backend changes under a read.
const CHANGED_WHILE_READ = new Set([
  "backend_profiles_config_changed",
  "local_backend_catalog_changed",
  "local_backend_descriptor_changed",
]);
const MAX_READS = 3;

/** The result of `read(options)`, which finds the local backend and its
 * profile, read again when another command switched the backend meanwhile. An
 * activation acts only on the service it found, so it reads once. */
export async function readPastSwitch(read, options = {}) {
  const most = options.activation ? 1 : MAX_READS;
  for (let reads = 1; ; reads += 1) {
    try {
      return await read(options);
    } catch (error) {
      if (reads === most || !CHANGED_WHILE_READ.has(error?.code)) throw error;
    }
  }
}
