import { join } from "node:path";
import { BackendTransportError } from "./backend-transport-error.mjs";
import { isDureBackendProfileIdV1 } from "./contracts/protocol-identity.mjs";
import { replaceOwnerStateFile } from "./local-backend.mjs";
import { readOwnerFile } from "./owner-file-read.mjs";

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
// Only the CLI writes it, through `changeBackendHostLinks`: an owner-only
// file replaced by a rename only while it still holds what was read, as every
// file beside the profiles is. The app only reads it.
const BACKEND_HOST_LINKS_SCHEMA_VERSION = 1;
const BACKEND_HOST_LINKS_KIND = "dure.backend_hosts";
const BACKEND_HOST_LINKS_FILE = "backend-hosts.json";
// As the app reads every catalog beside the profiles.
const MAX_BACKEND_HOST_LINKS_BYTES = 64 * 1024;
// As many as the profile catalog holds.
const MAX_BACKEND_HOST_LINKS = 32;
// A Host ID as the app makes them (src-tauri ssh/accepted.rs `valid_host_id`).
const APP_SSH_HOST_ID = /^[A-Za-z0-9_-]{1,2048}$/;

export function isAppSshHostId(value) {
  return typeof value === "string" && APP_SSH_HOST_ID.test(value);
}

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
      !isAppSshHostId(link.hostId) ||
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

/** `links` with profile `profileId` linked to `hostId` afresh, or to no Host
 * when that is undefined. A Host has one backend, the profile pinned for it
 * last, so another profile's link to it goes. Every other link stays as it
 * was read, with the fields a later release added. */
export function relinkBackendHost(links, profileId, hostId) {
  const next = new Map(
    [...links].filter(([id, link]) => id !== profileId && link.hostId !== hostId),
  );
  if (hostId !== undefined) next.set(profileId, Object.freeze({ profileId, hostId }));
  return next;
}

/** Every link the catalog in Dure home `root` holds; none where it has no
 * `backend-hosts.json`. */
export function readBackendHostLinks(root) {
  const source = readOwnerFile(join(root, BACKEND_HOST_LINKS_FILE), MAX_BACKEND_HOST_LINKS_BYTES);
  return source === null ? new Map() : parseBackendHostLinks(source);
}

/** Applies `change` (links → links) to the catalog in Dure home `root`, and
 * writes the result back when it differs, refusing when another writer
 * changed the file since it was read. Answers whether it wrote. */
export function changeBackendHostLinks(root, change) {
  const path = join(root, BACKEND_HOST_LINKS_FILE);
  const source = readOwnerFile(path, MAX_BACKEND_HOST_LINKS_BYTES);
  const links = source === null ? new Map() : parseBackendHostLinks(source);
  const next = backendHostLinksSource(change(links));
  if (next === backendHostLinksSource(links)) return false;
  replaceOwnerStateFile(path, next, source);
  return true;
}
