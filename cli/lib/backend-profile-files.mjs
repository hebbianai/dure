import { mkdirSync, unlinkSync } from "node:fs";
import { dirname, join } from "node:path";
import {
  BACKEND_PROFILES_KIND,
  BACKEND_PROFILES_SCHEMA_VERSION,
  BackendProfileError,
  MAX_BACKEND_PROFILES_READ_BYTES,
  MAX_BACKEND_PROFILES_WRITE_BYTES,
  parseBackendProfiles,
  parseProfileId,
  reachesSshDestination,
  resolveBackendProfilesPath,
} from "./backend-profiles.mjs";
import {
  BACKEND_HOST_LINKS_FILE,
  backendHostLinksSource,
  readBackendHostLinkCatalog,
  relinkBackendHost,
} from "./backend-host-links.mjs";
import {
  BACKEND_SSH_REFERENCES_FILE,
  BACKEND_SSH_REFERENCES_KIND,
  BACKEND_SSH_REFERENCES_SCHEMA_VERSION,
  MAX_BACKEND_SSH_REFERENCES_BYTES,
  parseBackendSshReferenceCatalog,
} from "./backend-ssh-references.mjs";
import {
  BACKEND_SSH_ROUTES_FILE,
  MAX_BACKEND_SSH_ROUTES_BYTES,
  backendSshRoutesSource,
  parseBackendSshRoutes,
} from "./backend-ssh-routes.mjs";
import { replaceOwnerStateFile } from "./local-backend.mjs";
import { readOwnerFile } from "./owner-file-read.mjs";

// The files an SSH backend profile is kept in, beside the profile catalog:
// its entry in backend-profiles.json, its references in
// backend-ssh-references.json, the alias it follows in
// backend-ssh-routes.json, the app SSH Host it is the backend of in
// backend-hosts.json, and the host keys it pins in
// backend-ssh/<ID>.known_hosts. `dure profiles add` writes them and
// `dure profiles remove` takes them out. Each file is read as an owner-only
// file and replaced by a rename only while it still holds what was read. The
// app takes a key it stops trusting out of every pinned copy, before and
// after it drops its own line for it
// (src-tauri/src/ssh/accepted/profile_pins.rs); `pinKnownHosts` asks the app
// again once its copy is in place, and takes the copy away when the app no
// longer allows it.

const MAX_KNOWN_HOSTS_BYTES = 64 * 1024;
const SSH_MATERIAL_DIRECTORY = "backend-ssh";

function fail(code, options) {
  throw new BackendProfileError(code, options);
}

export function catalogSource(profiles, base = {}) {
  return `${JSON.stringify(
    {
      ...base,
      schemaVersion: BACKEND_PROFILES_SCHEMA_VERSION,
      kind: BACKEND_PROFILES_KIND,
      profiles,
    },
    null,
    2,
  )}\n`;
}

/** The profile `profile.id` names already, refused when it reaches another
 * destination. */
export function assertDestinationAvailable(catalog, profile) {
  const existing = catalog.profiles.find((candidate) => candidate.id === profile.id);
  if (existing && !reachesSshDestination(existing.transport, profile.transport)) {
    fail("backend_profiles_add_profile_exists");
  }
  return existing;
}

/** Where Dure keeps the host keys profile `profileId` pins. */
function pinnedKnownHostsPath(root, profileId) {
  return join(root, SSH_MATERIAL_DIRECTORY, `${profileId}.known_hosts`);
}

/** Applies `change` to the references beside the profiles, and writes them
 * back when it answers that it changed something. Answers that. */
function changeSshReferences(root, change) {
  const path = join(root, BACKEND_SSH_REFERENCES_FILE);
  const source = readOwnerFile(path, MAX_BACKEND_SSH_REFERENCES_BYTES);
  const references =
    source === null ? new Map() : parseBackendSshReferenceCatalog(source);
  if (!change(references)) return false;
  const next = `${JSON.stringify(
    {
      schemaVersion: BACKEND_SSH_REFERENCES_SCHEMA_VERSION,
      kind: BACKEND_SSH_REFERENCES_KIND,
      references: [...references].map(([reference, entry]) => ({
        reference,
        ...entry,
      })),
    },
    null,
    2,
  )}\n`;
  parseBackendSshReferenceCatalog(next);
  replaceOwnerStateFile(path, next, source);
  return true;
}

const knownHostsReference = (profileId) => `known-hosts-profile:${profileId}`;
const credentialReference = (profileId) => `credential-profile:${profileId}`;

/** Record the alias profile `profileId` follows, or that it follows none.
 * Answers whether that changed. */
function writeSshRoute(root, profileId, alias) {
  const path = join(root, BACKEND_SSH_ROUTES_FILE);
  const source = readOwnerFile(path, MAX_BACKEND_SSH_ROUTES_BYTES);
  const routes = source === null ? new Map() : parseBackendSshRoutes(source);
  if (routes.get(profileId) === alias) return false;
  if (alias === undefined) routes.delete(profileId);
  else routes.set(profileId, alias);
  replaceOwnerStateFile(path, backendSshRoutesSource(routes), source);
  return true;
}

const HOST_LINK_CHANGE_ATTEMPTS = 5;

/**
 * Applies `change` (links → links) to the catalog in Dure home `root` and
 * writes the result back when it differs. Another CLI may write the file at
 * the same time: a write that finds the file changed since it was read starts
 * again from what is there, and one that finds `change` undone after its own
 * write applies it again. `change` must therefore change nothing the second
 * time it is applied. Answers whether it wrote.
 */
export function changeBackendHostLinks(root, change) {
  const path = join(root, BACKEND_HOST_LINKS_FILE);
  let wrote = false;
  for (let attempt = 0; ; attempt += 1) {
    const { source, links } = readBackendHostLinkCatalog(root);
    const next = backendHostLinksSource(change(links));
    if (next === backendHostLinksSource(links)) return wrote;
    if (attempt === HOST_LINK_CHANGE_ATTEMPTS) {
      // Still undone: another writer keeps taking it back.
      const error = new Error("backend-hosts.json kept changing while it was written");
      error.code = "local_backend_catalog_changed";
      throw error;
    }
    try {
      replaceOwnerStateFile(path, next, source);
      wrote = true;
    } catch (error) {
      if (error?.code !== "local_backend_catalog_changed") throw error;
    }
  }
}

/** Record that profile `profileId` is the backend of app SSH Host `hostId`,
 * or of none when that is undefined. The link only names which profile is a
 * Host's backend, and a profile without one is found by its address, so a
 * catalog that can't be read or written fails nothing else: answers whether
 * the link now holds (`linked`) and whether this changed it. */
function writeHostLink(root, profileId, hostId) {
  try {
    const changed = changeBackendHostLinks(root, (links) =>
      relinkBackendHost(links, profileId, hostId),
    );
    return { linked: true, changed };
  } catch {
    return { linked: false, changed: false };
  }
}

/** Writes `profile` into the catalog, in place of the one with its ID or
 * added; with `replaceOnly`, only in place of one, so a profile removed while
 * it was pinned again stays removed. */
export function writeProfile(catalogPath, profile, { replaceOnly = false } = {}) {
  const source = readOwnerFile(catalogPath, MAX_BACKEND_PROFILES_READ_BYTES);
  if (source === null) fail("backend_profiles_config_missing");
  const existing = assertDestinationAvailable(parseBackendProfiles(source), profile);
  if (replaceOnly && existing === undefined) fail("backend_profiles_selection_not_found");
  const document = JSON.parse(source);
  const entry = existing?.default ? { ...profile, default: true } : profile;
  const profiles = existing
    ? document.profiles.map((candidate) => (candidate.id === profile.id ? entry : candidate))
    : [...document.profiles, entry];
  const next = catalogSource(profiles, document);
  if (Buffer.byteLength(next, "utf8") > MAX_BACKEND_PROFILES_WRITE_BYTES) {
    fail("backend_profiles_config_too_large");
  }
  const written = parseBackendProfiles(next).profiles.find(
    (candidate) => candidate.id === profile.id,
  );
  replaceOwnerStateFile(catalogPath, next, source);
  return { profile: written, replaced: existing !== undefined };
}

/**
 * Pins `knownHosts` as the copy at `path` while `confirm` answers that the
 * app still trusts those keys: asked before the copy is written and again
 * once it is in place. Where the second answer was read before the app
 * dropped its own line for a key, the app's pass after that drop reads this
 * copy and takes the key out. Where it was read after, it refuses, and the
 * copy is taken away here. The copy from before is not put back, since the
 * app may have taken a key out of it that this write brought back, so the
 * profile pins nothing until it is added again. Once this and the app's
 * passes have finished, no copy keeps a key the app stopped trusting; until
 * then a copy written just as the key goes holds it for milliseconds, and one
 * this run is stopped before taking away keeps it (#2232).
 */
async function pinKnownHosts(path, knownHosts, confirm) {
  await confirm();
  replaceOwnerStateFile(path, knownHosts, readOwnerFile(path, MAX_KNOWN_HOSTS_BYTES));
  try {
    await confirm();
  } catch (error) {
    removePinnedCopy(path);
    throw error;
  }
}

/** Trust material and the route land before the profile, so a reader never
 * finds a profile whose references are missing; the link to `hostId`, the
 * app SSH Host the profile was pinned for, lands after it, and `hostLinked`
 * says whether it did. `confirm` answers whether the
 * keys may still be pinned (`pinKnownHosts`); nothing else is written when it
 * refuses. */
export async function persistProfile(
  root,
  catalogPath,
  profile,
  { knownHosts, keyPath, alias, hostId, confirm },
) {
  mkdirSync(join(root, SSH_MATERIAL_DIRECTORY), { recursive: true, mode: 0o700 });
  const knownHostsPath = pinnedKnownHostsPath(root, profile.id);
  await pinKnownHosts(knownHostsPath, knownHosts, confirm);
  changeSshReferences(root, (references) => {
    references.set(knownHostsReference(profile.id), {
      kind: "known_hosts_file",
      path: knownHostsPath,
    });
    if (keyPath === undefined) references.delete(credentialReference(profile.id));
    else references.set(credentialReference(profile.id), { kind: "identity_file", path: keyPath });
    return true;
  });
  writeSshRoute(root, profile.id, alias);
  const written = writeProfile(catalogPath, profile);
  // After the profile: a refused profile write takes no Host's link away,
  // and a profile written without its link is found by its address.
  return { ...written, hostLinked: writeHostLink(root, profile.id, hostId).linked };
}

/** Take profile `profileId`'s entry out of the catalog. The last one takes
 * the catalog with it, as before any profile was added. Answers whether the
 * catalog held it. */
function removeProfileEntry(catalogPath, profileId) {
  const source = readOwnerFile(catalogPath, MAX_BACKEND_PROFILES_READ_BYTES);
  if (source === null) return false;
  const existing = parseBackendProfiles(source).profiles.find(
    (candidate) => candidate.id === profileId,
  );
  if (!existing) return false;
  if (existing.transport.kind !== "ssh") fail("backend_profiles_remove_not_ssh");
  const document = JSON.parse(source);
  const profiles = document.profiles.filter((candidate) => candidate.id !== profileId);
  if (profiles.length > 0) {
    replaceOwnerStateFile(catalogPath, catalogSource(profiles, document), source);
  } else if (readOwnerFile(catalogPath, MAX_BACKEND_PROFILES_READ_BYTES) === source) {
    unlinkSync(catalogPath);
  } else {
    fail("backend_profiles_config_changed");
  }
  return true;
}

/** Delete Dure's own copy of pinned keys at `path`. Answers whether there
 * was one. */
function removePinnedCopy(path) {
  try {
    unlinkSync(path);
    return true;
  } catch (error) {
    if (error?.code === "ENOENT") return false;
    throw error;
  }
}

/**
 * Take the SSH profile `profileId` out of this computer's backend profiles,
 * with everything kept for it beside them: its references, the alias it
 * follows, its link to an app SSH Host and the host keys it pinned. The profile goes first, so a reader
 * never finds a profile whose references are missing, and running it again
 * finishes a removal cut short. Only Dure's own copy of the keys is deleted:
 * a key file or known_hosts a reference names elsewhere stays where it is.
 * Answers what went.
 */
export function removeSshProfile(profileId, { environment = process.env } = {}) {
  parseProfileId(profileId);
  const catalogPath = resolveBackendProfilesPath({ environment });
  const root = dirname(catalogPath);
  const removed = {
    profile: removeProfileEntry(catalogPath, profileId),
    references: changeSshReferences(root, (references) =>
      [knownHostsReference(profileId), credentialReference(profileId)]
        .map((reference) => references.delete(reference))
        .includes(true),
    ),
    route: writeSshRoute(root, profileId, undefined),
    pinnedKeys: removePinnedCopy(pinnedKnownHostsPath(root, profileId)),
    // Last, and never in the way: a link left behind names no profile.
    hostLink: writeHostLink(root, profileId, undefined).changed,
  };
  if (!Object.values(removed).includes(true)) fail("backend_profiles_selection_not_found");
  return removed;
}
