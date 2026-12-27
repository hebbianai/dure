/**
 * The profile this machine's catalog holds for its managed local backend:
 * what it says of a service (local-backend.mjs joins or starts that), whether
 * the catalog still says it, and reading both while the backend is switched.
 */
import {
  CONTROL_PLANE_CAPABILITIES,
  KNOWN_CONTROL_PLANE_CAPABILITIES,
} from "./control-plane-contract.mjs";

export const LOCAL_PROFILE_ID = "local";
export const LOCAL_BACKEND_ID = "dure-local";

/** The profile of the service `descriptor` names, held to `capabilities`. */
export function profileForDescriptor(descriptor, capabilities = CONTROL_PLANE_CAPABILITIES, platform = process.platform) {
  return {
    id: LOCAL_PROFILE_ID,
    default: true,
    transport: {
      kind: "local",
      endpoint: platform === "win32"
        ? { kind: "windows_named_pipe", name: descriptor.socketPath }
        : { kind: "unix_socket", path: descriptor.socketPath },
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
  return profileForDescriptor(descriptor, KNOWN_CONTROL_PLANE_CAPABILITIES.filter((capability) =>
    backend.capabilities.includes(capability)));
}

const MAX_CATALOG_WRITE_ATTEMPTS = 5;

/** Whether two canonical managed local profiles name the same backend
 * generation and socket path. */
function sameLocalAuthority(left, right) {
  return left?.expected?.backendId === right?.expected?.backendId &&
    left?.expected?.generation === right?.expected?.generation &&
    left?.transport?.endpoint?.kind === right?.transport?.endpoint?.kind &&
    left?.transport?.endpoint?.name === right?.transport?.endpoint?.name &&
    left?.transport?.endpoint?.path === right?.transport?.endpoint?.path;
}

/** Whether the catalog's `recorded` profile still says what `current` does. A
 * newer client may have recorded more of what the same service serves. */
function recordsProfile(recorded, current) {
  return sameLocalAuthority(recorded, current) &&
    current.expected.capabilities.every((capability) => recorded.expected.capabilities?.includes(capability));
}

/**
 * Record `currentProfile` into the live `backend-profiles.json` catalog as it
 * is now, preserving unrelated profile additions, updates or removals made
 * while the backend was switching. Still fails with
 * `local_backend_catalog_changed` when the catalog vanished, when the `local`
 * profile was removed or replaced by a non-managed profile, or when another
 * command recorded a different backend for the `local` profile meanwhile.
 */
export function recordCanonicalLocalProfile({
  expectedPrevious,
  currentProfile,
  isCanonical,
  parseCatalog,
  readCatalogSource,
  replaceCatalogSource,
  fail,
}) {
  for (let attempt = 0; ; attempt += 1) {
    const source = readCatalogSource();
    if (source === null) fail("local_backend_catalog_changed");
    const observed = parseCatalog(source);
    const selected = observed.profiles.find((candidate) => candidate.id === LOCAL_PROFILE_ID);
    if (!selected || !isCanonical(selected)) {
      fail("local_backend_catalog_changed");
    }
    if (recordsProfile(selected, currentProfile)) {
      return observed;
    }
    if (!sameLocalAuthority(selected, expectedPrevious) && !sameLocalAuthority(selected, currentProfile)) {
      fail("local_backend_catalog_changed");
    }
    const document = JSON.parse(source);
    const updated = { ...currentProfile, default: selected.default };
    document.profiles = document.profiles.map((candidate) =>
      candidate.id === LOCAL_PROFILE_ID ? updated : candidate,
    );
    const next = `${JSON.stringify(document, null, 2)}\n`;
    try {
      replaceCatalogSource(next, source);
      return parseCatalog(next);
    } catch (error) {
      if (error?.code !== "local_backend_catalog_changed" || attempt === MAX_CATALOG_WRITE_ATTEMPTS - 1) {
        throw error;
      }
    }
  }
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
