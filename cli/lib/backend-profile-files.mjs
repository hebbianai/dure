import { retryWhileHeld } from "./owner-file.mjs";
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
  projectBackendProfile,
  reachesSshDestination,
  resolveBackendProfilesPath,
  sshHostForBackendProfile,
  sshProfileReferences,
} from "./backend-profiles.mjs";
import {
  BACKEND_HOST_LINKS_FILE,
  backendHostLinksOrNone,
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
  resolveBackendSshReferencesFromEnvironment,
} from "./backend-ssh-references.mjs";
import {
  BACKEND_SSH_ROUTES_FILE,
  MAX_BACKEND_SSH_ROUTES_BYTES,
  backendSshRoutesSource,
  parseBackendSshRoutes,
} from "./backend-ssh-routes.mjs";
import { recordProfileRemoval } from "./backend-profile-removals.mjs";
import { pinnedKeyCount } from "./backend-ssh-options.mjs";
import { replaceOwnerStateFile } from "./local-backend.mjs";
import { readOwnerFile } from "./owner-file-read.mjs";

// The files an SSH backend profile is kept in, beside the profile catalog:
// its entry in backend-profiles.json, its references in
// backend-ssh-references.json, the alias it follows in
// backend-ssh-routes.json, the app SSH Host it is the backend of in
// backend-hosts.json, and the host keys it pins in
// backend-ssh/<ID>.known_hosts. `dure profiles add` writes them and
// `dure profiles remove` takes them out, recording the profile's removal
// first in backend-profile-removals.d/ (backend-profile-removals.mjs). Each
// file is read as an owner-only file and replaced by a rename only while it
// still holds what was read.
//
// The app writes the pinned host keys itself, under its own trust lock, from
// the keys it trusts at that moment (src-tauri/src/ssh/trust/profile_pin.rs,
// #2232), so a pin and a key it stops trusting never overlap. Only for an app
// before that does this CLI write them (`pinKnownHosts`).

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
 * Pins `knownHosts` as the copy at `path`, for an app before
 * `profile_pins_v1`, which can't write it itself: only while `confirm`
 * answers that the app still trusts those keys, asked before the copy is
 * written and again once it is in place. Where the second answer was read
 * before the app dropped its own line for a key, the app's pass after that
 * drop reads this copy and takes the key out. Where it was read after, it
 * refuses, and the copy is taken away here. The copy from before is not put
 * back, since the app may have taken a key out of it that this write brought
 * back, so the profile pins nothing until it is added again. Once this and
 * the app's passes have finished, no copy keeps a key the app stopped
 * trusting; until then a copy written just as the key goes holds it for
 * milliseconds, and one this run is stopped before taking away keeps it.
 */
export async function pinKnownHosts(path, knownHosts, confirm) {
  mkdirSync(dirname(path), { recursive: true, mode: 0o700 });
  await confirm();
  replaceOwnerStateFile(path, knownHosts, readOwnerFile(path, MAX_KNOWN_HOSTS_BYTES));
  try {
    await confirm();
  } catch (error) {
    removePinnedCopy(path);
    throw error;
  }
}

const NOT_ADDED = "the profile was not added";

/** What profile `profileId` pins now, for an add the host's keys stopped:
 * nothing was written for a new one, and a refresh may be left pinning no
 * key. */
function pinnedNow(root, catalogPath, profileId) {
  const source = readOwnerFile(catalogPath, MAX_BACKEND_PROFILES_READ_BYTES);
  const listed =
    source !== null &&
    parseBackendProfiles(source).profiles.some((candidate) => candidate.id === profileId);
  if (!listed) return NOT_ADDED;
  const copy = readOwnerFile(pinnedKnownHostsPath(root, profileId), MAX_KNOWN_HOSTS_BYTES);
  const count = copy === null ? 0 : pinnedKeyCount(copy);
  return count === 0
    ? `profile ${profileId} now pins no host key, so it won't connect until it is added again`
    : `profile ${profileId} still pins ${count} host ${count === 1 ? "key" : "keys"}`;
}

/** Refusals over the host's keys, by the code this CLI reports them with:
 * its own, and the app's refusal of a pin. */
const KEY_REFUSALS = Object.freeze({
  backend_profiles_add_host_key_changed: "backend_profiles_add_host_key_changed",
  backend_profiles_add_host_key_unknown: "backend_profiles_add_host_key_unknown",
  backend_profiles_add_host_key_certified_only: "backend_profiles_add_host_key_certified_only",
  ssh_host_keys_changed: "backend_profiles_add_host_key_changed",
});

/** `failure` with `sentence` after it. */
function followedBy(failure, sentence) {
  const capitalized = `${sentence[0].toUpperCase()}${sentence.slice(1)}`;
  return /[.!?]$/.test(failure) ? `${failure} ${capitalized}` : `${failure}; ${sentence}`;
}

/** A pin's failure, saying what the profile pins now: a refusal over the
 * host's keys in place of whether it was added, and any other failure of a
 * refresh after its own words, since an app before profile_pins_v1 has this
 * CLI take the new copy away on any refusal. Where what it pins can't be
 * read, the failure stays as it was. */
function sayingWhatIsPinned(root, catalogPath, profileId, error) {
  let now;
  try {
    now = pinnedNow(root, catalogPath, profileId);
  } catch {
    return error;
  }
  const code = Object.hasOwn(KEY_REFUSALS, error?.code ?? "") ? KEY_REFUSALS[error.code] : undefined;
  if (code === undefined) {
    if (error instanceof Error && now !== NOT_ADDED) error.message = `${followedBy(error.message, now)}.`;
    return error;
  }
  const said = code === "backend_profiles_add_host_key_changed" ? undefined : error.detail;
  const detail = said === undefined ? now : followedBy(said, now);
  return new BackendProfileError(code, { detail, cause: error });
}

/** Trust material and the route land before the profile, so a reader never
 * finds a profile whose references are missing; the link to `hostId`, the
 * app SSH Host the profile was pinned for, lands after it, and `hostLinked`
 * says whether it did. `pin(path)` puts the copy of `knownHosts` at `path`:
 * the app writes it, or for an app before that this CLI does
 * (`pinKnownHosts`); nothing else is written when it refuses. Once the
 * profile is written, its copy is read once more: a key Dure stopped trusting
 * since has left it, and the add says what the profile pins rather than
 * reporting it added. */
export async function persistProfile(
  root,
  catalogPath,
  profile,
  { knownHosts, keyPath, alias, hostId, pin },
) {
  const knownHostsPath = pinnedKnownHostsPath(root, profile.id);
  try {
    await pin(knownHostsPath);
  } catch (error) {
    throw sayingWhatIsPinned(root, catalogPath, profile.id, error);
  }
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
  const hostLinked = writeHostLink(root, profile.id, hostId).linked;
  if (readOwnerFile(knownHostsPath, MAX_KNOWN_HOSTS_BYTES) !== knownHosts) {
    fail("backend_profiles_add_host_key_changed", {
      detail: pinnedNow(root, catalogPath, profile.id),
    });
  }
  return { ...written, hostLinked };
}

/** Take profile `profileId`'s entry out of the catalog, once its removal is
 * recorded: the consents this computer's backend keeps for it never hold
 * again. The last one takes the catalog with it, as before any profile was
 * added. Answers whether the catalog held it. */
function removeProfileEntry(catalogPath, profileId, destination) {
  const source = readOwnerFile(catalogPath, MAX_BACKEND_PROFILES_READ_BYTES);
  if (source === null) return false;
  const existing = parseBackendProfiles(source).profiles.find(
    (candidate) => candidate.id === profileId,
  );
  if (!existing) return false;
  if (existing.transport.kind !== "ssh") fail("backend_profiles_remove_not_ssh");
  // A server removal can take minutes. The same ID may now name another account.
  if (destination && !reachesSshDestination(existing.transport, destination)) {
    fail("backend_profiles_config_changed");
  }
  recordProfileRemoval(dirname(catalogPath), profileId);
  const document = JSON.parse(source);
  const profiles = document.profiles.filter((candidate) => candidate.id !== profileId);
  if (profiles.length > 0) {
    replaceOwnerStateFile(catalogPath, catalogSource(profiles, document), source);
  } else if (readOwnerFile(catalogPath, MAX_BACKEND_PROFILES_READ_BYTES) === source) {
    retryWhileHeld(() => unlinkSync(catalogPath));
  } else {
    fail("backend_profiles_config_changed");
  }
  // Recorded again once it is gone: a consent given while it was being
  // removed, which the backend kept as it handled the first record, is
  // dropped too. The first record already holds everything given before, so
  // a failure here changes nothing that removal promised.
  try {
    recordProfileRemoval(dirname(catalogPath), profileId);
  } catch {
    // The first record stands.
  }
  return true;
}

/** Delete Dure's own copy of pinned keys at `path`. Answers whether there
 * was one. */
function removePinnedCopy(path) {
  try {
    retryWhileHeld(() => unlinkSync(path));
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
export function removeSshProfile(profileId, { environment = process.env } = {}, destination) {
  parseProfileId(profileId);
  const catalogPath = resolveBackendProfilesPath({ environment });
  const root = dirname(catalogPath);
  const removed = {
    profile: removeProfileEntry(catalogPath, profileId, destination),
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

/**
 * A profile as `dure profiles list`, `show` and `resolve` print it. An SSH one
 * says whether it pins a host key now, as a connection reads its copy
 * (`hostKeysPinned`): false where Dure took every key out of it or the copy
 * is gone, so it connects nowhere until it is added again (#2232), and null
 * where its trust material can't be read at all.
 */
export function listedBackendProfile(
  profile,
  environment = process.env,
  { catalog, sshHosts, links } = {},
) {
  const projected = projectBackendProfile(profile);
  if (profile.transport.kind !== "ssh") return projected;
  let hostKeysPinned = true;
  try {
    resolveBackendSshReferencesFromEnvironment(
      sshProfileReferences(profile),
      environment,
    );
  } catch (error) {
    hostKeysPinned = error?.code === "backend_transport_host_key_not_pinned" ? false : null;
  }
  const host = Array.isArray(sshHosts) && sshHosts.length > 0
    ? sshHostForBackendProfile(
        catalog ?? { profiles: [profile] },
        profile,
        sshHosts,
        links ?? backendHostLinksOrNone({ environment }),
      )
    : undefined;
  return {
    ...projected,
    hostKeysPinned,
    ...(host ? { hostId: host.id, ...(host.name ? { hostName: host.name } : {}) } : {}),
  };
}

/** Projects every profile in `catalog`, reading `backend-hosts.json` at most once. */
export function listedBackendProfiles(catalog, environment = process.env, { sshHosts } = {}) {
  const profiles = Array.isArray(catalog) ? catalog : catalog.profiles;
  const fullCatalog = Array.isArray(catalog) ? { profiles } : catalog;
  const links = Array.isArray(sshHosts) && sshHosts.length > 0
    ? backendHostLinksOrNone({ environment })
    : undefined;
  return profiles.map((profile) =>
    listedBackendProfile(profile, environment, { catalog: fullCatalog, sshHosts, links }),
  );
}
