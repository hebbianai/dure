import { dirname, join } from "node:path";
import { resolveBackendProfilesPath } from "./backend-profiles.mjs";
import { readBackendSshCatalog } from "./backend-ssh-material.mjs";
import { BackendTransportError } from "./backend-transport-error.mjs";
import { isDureBackendProfileIdV1 } from "./contracts/protocol-identity.mjs";
import { isSshHostWord } from "./ssh-config-address.mjs";

// The SSH config alias each backend profile follows when it dials, beside
// backend-ssh-references.json and written by the same `dure profiles add`.
// It is a file of its own because every Dure before it parses that catalog
// strictly and would refuse all SSH profiles over an entry it doesn't know.
// Such a Dure never opens this file, and dials each profile's saved address.
const BACKEND_SSH_ROUTES_SCHEMA_VERSION = 1;
const BACKEND_SSH_ROUTES_KIND = "dure.backend_ssh_routes";
export const BACKEND_SSH_ROUTES_FILE = "backend-ssh-routes.json";
export const MAX_BACKEND_SSH_ROUTES_BYTES = 64 * 1024;
const MAX_BACKEND_SSH_ROUTES = 64;

function unavailable() {
  throw new BackendTransportError("backend_transport_reference_unavailable");
}

function onlyKeys(value, keys) {
  return (
    value !== null &&
    typeof value === "object" &&
    !Array.isArray(value) &&
    Object.keys(value).length === keys.length &&
    keys.every((key) => Object.hasOwn(value, key))
  );
}

/** Profile ID → the alias it follows. */
export function parseBackendSshRoutes(source) {
  let value;
  try {
    value = JSON.parse(source);
  } catch {
    unavailable();
  }
  if (
    !onlyKeys(value, ["schemaVersion", "kind", "routes"]) ||
    value.schemaVersion !== BACKEND_SSH_ROUTES_SCHEMA_VERSION ||
    value.kind !== BACKEND_SSH_ROUTES_KIND ||
    !Array.isArray(value.routes) ||
    value.routes.length > MAX_BACKEND_SSH_ROUTES
  ) {
    unavailable();
  }
  const routes = new Map();
  for (const route of value.routes) {
    if (
      !onlyKeys(route, ["profileId", "sshConfigAlias"]) ||
      !isDureBackendProfileIdV1(route.profileId) ||
      !isSshHostWord(route.sshConfigAlias) ||
      routes.has(route.profileId)
    ) {
      unavailable();
    }
    routes.set(route.profileId, route.sshConfigAlias);
  }
  return routes;
}

export function backendSshRoutesSource(routes) {
  const source = `${JSON.stringify(
    {
      schemaVersion: BACKEND_SSH_ROUTES_SCHEMA_VERSION,
      kind: BACKEND_SSH_ROUTES_KIND,
      routes: [...routes].map(([profileId, sshConfigAlias]) => ({
        profileId,
        sshConfigAlias,
      })),
    },
    null,
    2,
  )}\n`;
  parseBackendSshRoutes(source);
  return source;
}

function backendSshRoutesPath(environment) {
  return join(
    dirname(resolveBackendProfilesPath({ environment })),
    BACKEND_SSH_ROUTES_FILE,
  );
}

/** The route profile `profileId` follows, or undefined for one that dials its
 * saved address. */
export function readBackendSshRoute(profileId, environment) {
  const source = readBackendSshCatalog(
    backendSshRoutesPath(environment),
    MAX_BACKEND_SSH_ROUTES_BYTES,
    environment,
  );
  const alias = source === null ? undefined : parseBackendSshRoutes(source).get(profileId);
  return alias === undefined ? undefined : Object.freeze({ sshConfigAlias: alias });
}
