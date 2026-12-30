import { dirname, join } from "node:path";
import { resolveBackendProfilesPath } from "./backend-profiles.mjs";
import { readBackendSshCatalog } from "./backend-ssh-material.mjs";
import { BackendTransportError } from "./backend-transport-error.mjs";
import { isDureBackendProfileIdV1, isDureSshHostIdV1 } from "./contracts/protocol-identity.mjs";

// Which app SSH Host each backend profile is that Host's backend for (#1949),
// beside the profile catalog. `dure profiles add --host` and `dure backend
// install --host` record the Host a profile was pinned for; `dure profiles
// remove` takes the link out with the profile. The app reads it to tell which
// profile is a Host's backend, instead of matching profiles by address
// (src-tauri: `dure_backend_profiles`).
//
// It is a file of its own because every Dure before it parses the profile
// catalog strictly and would refuse every profile over a field it doesn't
// know. A link may carry fields this release doesn't know: a later one adds
// the backend's instance there, and this one still reads the Host.
//
// Only the CLI writes it, through `changeBackendHostLinks` in
// backend-profile-files.mjs, as every file beside the profiles. The app only
// reads it.
const BACKEND_HOST_LINKS_SCHEMA_VERSION = 1;
const BACKEND_HOST_LINKS_KIND = "dure.backend_hosts";
export const BACKEND_HOST_LINKS_FILE = "backend-hosts.json";
// As the app reads every catalog beside the profiles.
const MAX_BACKEND_HOST_LINKS_BYTES = 64 * 1024;
// As many as the profile catalog holds.
const MAX_BACKEND_HOST_LINKS = 32;

function unavailable() {
  throw new BackendTransportError("backend_transport_reference_unavailable");
}

const isObject = (value) =>
  value !== null && typeof value === "object" && !Array.isArray(value);

/** Profile ID → its link: the app SSH Host it is the backend of, as
 * `hostId`, with any field a later release added. One Host has one profile,
 * and one profile one Host. */
export function parseBackendHostLinks(source) {
  let value;
  try {
    value = JSON.parse(source);
  } catch {
    unavailable();
  }
  if (
    !isObject(value) ||
    Object.keys(value).length !== 3 ||
    value.schemaVersion !== BACKEND_HOST_LINKS_SCHEMA_VERSION ||
    value.kind !== BACKEND_HOST_LINKS_KIND ||
    !Array.isArray(value.links) ||
    value.links.length > MAX_BACKEND_HOST_LINKS
  ) {
    unavailable();
  }
  const links = new Map();
  const hosts = new Set();
  for (const link of value.links) {
    if (
      !isObject(link) ||
      !isDureBackendProfileIdV1(link.profileId) ||
      !isDureSshHostIdV1(link.hostId) ||
      links.has(link.profileId) ||
      hosts.has(link.hostId)
    ) {
      unavailable();
    }
    links.set(link.profileId, Object.freeze({ ...link }));
    hosts.add(link.hostId);
  }
  return links;
}

export function backendHostLinksSource(links) {
  const source = `${JSON.stringify(
    {
      schemaVersion: BACKEND_HOST_LINKS_SCHEMA_VERSION,
      kind: BACKEND_HOST_LINKS_KIND,
      links: [...links.values()],
    },
    null,
    2,
  )}\n`;
  parseBackendHostLinks(source);
  if (Buffer.byteLength(source, "utf8") > MAX_BACKEND_HOST_LINKS_BYTES) unavailable();
  return source;
}

/** `links` with profile `profileId` linked to `hostId`, or to no Host when
 * that is undefined. A Host has one backend, the profile pinned for it last,
 * so another profile's link to it goes. A link that already holds stays as
 * it was, with the fields a later release added, so applying it twice
 * changes nothing; so does every other link. */
export function relinkBackendHost(links, profileId, hostId) {
  const next = new Map();
  for (const [id, link] of links) {
    if (id === profileId ? link.hostId === hostId : link.hostId !== hostId) next.set(id, link);
  }
  if (hostId !== undefined && !next.has(profileId)) {
    next.set(profileId, Object.freeze({ profileId, hostId }));
  }
  return next;
}

/** The catalog in Dure home `root`, as its source and its links, read as an
 * owner-only file the way every catalog beside the profiles is. */
export function readBackendHostLinkCatalog(root) {
  const source = readBackendSshCatalog(
    join(root, BACKEND_HOST_LINKS_FILE),
    MAX_BACKEND_HOST_LINKS_BYTES,
    { DURE_HOME: root },
  );
  return { source, links: source === null ? new Map() : parseBackendHostLinks(source) };
}

/** Every link the catalog in Dure home `root` holds; none where it has no
 * `backend-hosts.json`. */
export function readBackendHostLinks(root) {
  return readBackendHostLinkCatalog(root).links;
}

/** The links beside the profile catalog a command in `environment` uses, or
 * none where this CLI can't read them (a later release's, a hand edit). Links
 * only narrow which profile is a Host's backend, so each profile is then
 * matched by address, as before links, as the app does. */
export function backendHostLinksOrNone({ environment = process.env } = {}) {
  try {
    return readBackendHostLinks(dirname(resolveBackendProfilesPath({ environment })));
  } catch {
    return new Map();
  }
}
