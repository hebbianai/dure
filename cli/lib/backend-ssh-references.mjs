import { dirname, isAbsolute, join } from "node:path";
import { backendHostLinksOrNone } from "./backend-host-links.mjs";
import { resolveBackendProfilesPath } from "./backend-profiles.mjs";
import { BackendTransportError } from "./backend-transport.mjs";
import {
  pinBackendSshMaterial,
  readBackendSshCatalog,
  selectBackendSshMaterial,
  selectPinnedKnownHosts,
} from "./backend-ssh-material.mjs";
import { readBackendSshRoute } from "./backend-ssh-routes.mjs";
import { isDureBackendProfileIdV1 } from "./contracts/protocol-identity.mjs";

export const BACKEND_SSH_REFERENCES_SCHEMA_VERSION = 1;
export const BACKEND_SSH_REFERENCES_KIND = "dure.backend_ssh_references";
export const BACKEND_SSH_REFERENCES_FILE = "backend-ssh-references.json";
export const MAX_BACKEND_SSH_REFERENCES_BYTES = 64 * 1024;
export const MAX_BACKEND_SSH_REFERENCES = 64;

const MAX_PATH_BYTES = 1024;
const KINDS = Object.freeze({
  "credential-profile:": "identity_file",
  "known-hosts-profile:": "known_hosts_file",
});

function unavailable() {
  throw new BackendTransportError("backend_transport_reference_unavailable");
}

function onlyKeys(value, keys) {
  return (
    value !== null &&
    typeof value === "object" &&
    !Array.isArray(value) &&
    Object.keys(value).every((key) => keys.has(key))
  );
}

function parseReference(reference, kind) {
  if (typeof reference !== "string" || typeof kind !== "string") unavailable();
  const prefix = Object.keys(KINDS).find((candidate) =>
    reference.startsWith(candidate),
  );
  const profileId = prefix === undefined ? "" : reference.slice(prefix.length);
  if (
    prefix === undefined ||
    KINDS[prefix] !== kind ||
    !isDureBackendProfileIdV1(profileId)
  ) {
    unavailable();
  }
  return reference;
}

export function parseBackendSshReferenceCatalog(source) {
  let value;
  try {
    value = JSON.parse(source);
  } catch {
    unavailable();
  }
  if (
    !onlyKeys(value, new Set(["schemaVersion", "kind", "references"])) ||
    value.schemaVersion !== BACKEND_SSH_REFERENCES_SCHEMA_VERSION ||
    value.kind !== BACKEND_SSH_REFERENCES_KIND ||
    !Array.isArray(value.references) ||
    value.references.length > MAX_BACKEND_SSH_REFERENCES
  ) {
    unavailable();
  }
  const references = new Map();
  for (const entry of value.references) {
    if (!onlyKeys(entry, new Set(["reference", "kind", "path"]))) unavailable();
    const reference = parseReference(entry.reference, entry.kind);
    if (references.has(reference)) unavailable();
    if (
      typeof entry.path !== "string" ||
      !isAbsolute(entry.path) ||
      Buffer.byteLength(entry.path, "utf8") > MAX_PATH_BYTES ||
      /[\u0000-\u001f\u007f]/.test(entry.path)
    ) {
      unavailable();
    }
    references.set(reference, { kind: entry.kind, path: entry.path });
  }
  return references;
}

function catalogPath(environment) {
  return join(
    dirname(resolveBackendProfilesPath({ environment })),
    BACKEND_SSH_REFERENCES_FILE,
  );
}

function referencePath(references, reference, kind) {
  const parsedReference = parseReference(reference, kind);
  const entry = references.get(parsedReference);
  if (!entry || entry.kind !== kind) unavailable();
  return entry.path;
}

/** Profile `profileId`'s pinned host keys at `path`, refused with its own
 * code where they are gone or pin no key. */
function pinnedKnownHosts(profileId, path, environment) {
  return selectPinnedKnownHosts(path, () => {
    throw new BackendTransportError("backend_transport_host_key_not_pinned", {
      details: {
        nextStep:
          "Check the server's key in Dure, then add the profile again with " +
          `\`dure profiles add ${profileId} --host <SSH host ID>\``,
      },
    });
  }, environment);
}

function resolveCatalogReferences({ auth, profileId, trust }, environment) {
  const source = readBackendSshCatalog(
    catalogPath(environment),
    MAX_BACKEND_SSH_REFERENCES_BYTES,
    environment,
  );
  if (source === null) return null;
  const references = parseBackendSshReferenceCatalog(source);
  // Check the pins before the identity and route, so a withdrawal keeps
  // its specific diagnosis even if a second file is unreadable.
  return {
    knownHostsFile: referencePath(references, trust.reference, "known_hosts_file"),
    get identityFile() {
      return referencePath(references, auth.reference, "identity_file");
    },
    get sshConfigAlias() {
      return readBackendSshRoute(profileId, environment)?.sshConfigAlias;
    },
  };
}

function resolveCompatibilityReferences(profileId, environment) {
  if (environment.DURE_BACKEND_SSH_REFERENCE_PROFILE !== profileId) unavailable();
  return {
    knownHostsFile: environment.DURE_BACKEND_KNOWN_HOSTS_FILE,
    identityFile: environment.DURE_BACKEND_IDENTITY_FILE,
  };
}

/** What this computer connects an SSH profile with: `pin()` snapshots its
 * known_hosts and key for one connection, `hostKeys()` the keys that
 * known_hosts pins (`pinnedHostKeys`), and `route` is the SSH config alias the
 * profile follows, which only the profile catalog's own Dure home holds. */
export function resolveBackendSshReferencesFromEnvironment(
  { auth, profileId, trust, ssh },
  environment = process.env,
) {
  if (
    !auth ||
    !trust ||
    !isDureBackendProfileIdV1(profileId) ||
    trust.kind !== "known_hosts" ||
    (auth.kind !== "ssh_agent" && auth.kind !== "identity_file")
  ) {
    unavailable();
  }
  parseReference(trust.reference, "known_hosts_file");
  if (auth.kind === "identity_file") {
    parseReference(auth.reference, "identity_file");
  }
  const paths = ssh ?? resolveCatalogReferences({ auth, profileId, trust }, environment)
    ?? resolveCompatibilityReferences(profileId, environment);
  const material = { knownHostsFile: pinnedKnownHosts(profileId, paths.knownHostsFile, environment) };
  if (auth.kind === "identity_file") material.identityFile = selectBackendSshMaterial(paths.identityFile);
  const { sshConfigAlias } = paths;
  const route = sshConfigAlias && Object.freeze({ sshConfigAlias });
  return Object.freeze({
    pin: () => pinBackendSshMaterial(material, environment),
    hostKeys: () => material.knownHostsFile.hostKeys,
    // Only saved profiles have a Host link to refresh. Read it on refusal.
    hostLink: (id) => backendHostLinksOrNone({ environment }).get(id),
    ...(route ? { route } : {}),
  });
}
