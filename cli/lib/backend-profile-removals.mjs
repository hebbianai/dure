// The record of backend profiles taken out of the catalog
// (backend-profile-removals.d/, beside backend-profiles.json, #2202): an
// owner-only directory with one file per removal,
// `<profileId>-<removedAtMs>.json`, holding those two fields. `dure profiles
// remove` adds one before the profile goes: written beside the directory,
// then linked into it, so it never takes another's place. This computer's
// backend drops the consents and relays given for each recorded profile, then
// unlinks exactly the files it handled, so a removal recorded meanwhile is
// never lost. A profile added again under the same ID, pointing where it did
// and pinning what it did, so starts with none, even while that backend is
// down. Its format is the Rust reader's
// (crates/dure-app/backend-client/src/profile_removals.rs), and both are held
// to the cases in crates/dure-app/backend-client/testdata/backend-profile-removals.json.
import {
  closeSync,
  fsyncSync,
  linkSync,
  lstatSync,
  mkdirSync,
  openSync,
  readdirSync,
  unlinkSync,
  writeSync,
} from "node:fs";
import { join } from "node:path";
import { isDureBackendProfileIdV1 } from "./contracts/protocol-identity.mjs";
import { BackendProfileError } from "./backend-profiles.mjs";
import { profileFileStaging } from "./profile-file-staging.mjs";
import { retryWhileHeld, syncDirectory, ownerDirectory } from "./owner-file.mjs";
import { readOwnerFile } from "./owner-file-read.mjs";

export const BACKEND_PROFILE_REMOVALS_DIRECTORY = "backend-profile-removals.d";
/** At most this many removals wait to be handled: one more is refused, never one dropped. */
export const MAX_PROFILE_REMOVALS = 256;
const MAX_ENTRY_BYTES = 4 * 1024;

function fail(code) {
  throw new BackendProfileError(code);
}

const exactKeys = (value, keys) =>
  value !== null && typeof value === "object" && !Array.isArray(value) &&
  Object.keys(value).length === keys.length && keys.every((key) => Object.hasOwn(value, key));

/** The name of a removal's file in the directory. */
export function profileRemovalFileName({ profileId, removedAtMs }) {
  return `${profileId}-${removedAtMs}.json`;
}

/** The removal an entry named `fileName` holding `source` records: its
 * fields must be the ones its name says. Refused as unreadable otherwise. */
export function parseProfileRemoval(fileName, source) {
  let removal;
  try {
    removal = JSON.parse(source);
  } catch {
    fail("backend_profiles_removals_unreadable");
  }
  const sound =
    exactKeys(removal, ["profileId", "removedAtMs"]) &&
    isDureBackendProfileIdV1(removal.profileId) &&
    Number.isSafeInteger(removal.removedAtMs) &&
    removal.removedAtMs >= 0 &&
    profileRemovalFileName(removal) === fileName;
  if (!sound) fail("backend_profiles_removals_unreadable");
  return { profileId: removal.profileId, removedAtMs: removal.removedAtMs };
}

/** The directory in Dure home `root`, made owner-only where there is none;
 * refused where it isn't this account's alone. */
function removalsDirectory(root) {
  const path = join(root, BACKEND_PROFILE_REMOVALS_DIRECTORY);
  try {
    mkdirSync(path, { mode: 0o700 });
  } catch (error) {
    if (error?.code !== "EEXIST") fail("backend_profiles_removals_unwritable");
  }
  let stat;
  try {
    stat = lstatSync(path);
  } catch {
    fail("backend_profiles_removals_unreadable");
  }
  if (!ownerDirectory(stat)) {
    fail("backend_profiles_removals_unreadable");
  }
  return path;
}

/** Every removal the directory at `path` holds; refused as unreadable when
 * an entry isn't one. */
function recordedRemovals(path, options) {
  let names;
  try {
    names = readdirSync(path);
  } catch {
    fail("backend_profiles_removals_unreadable");
  }
  const removals = [];
  for (const name of names) {
    let source;
    try {
      source = readOwnerFile(join(path, name), MAX_ENTRY_BYTES, options);
    } catch {
      fail("backend_profiles_removals_unreadable");
    }
    // Taken out by the backend while it was listed.
    if (source !== null) removals.push(parseProfileRemoval(name, source));
  }
  return removals;
}

/**
 * Records that profile `profileId` is taken out of the catalog in Dure home
 * `root`, before it goes: a file of its own, which no other removal's can
 * replace. A record that can't be read or is full refuses the removal, which
 * then changes nothing.
 */
export function recordProfileRemoval(root, profileId, nowMs = Date.now(), { platform = process.platform } = {}) {
  const path = removalsDirectory(root);
  // Beside the directory, so the backend never reads one half written.
  const staging = profileFileStaging(root, "backend-profile-removal");
  if (recordedRemovals(path, { platform, staging }).length >= MAX_PROFILE_REMOVALS) {
    fail("backend_profiles_removals_full");
  }
  const removal = { profileId, removedAtMs: nowMs };
  const staged = staging.newPath();
  let descriptor;
  try {
    descriptor = openSync(staged, "wx", 0o600);
    writeSync(descriptor, `${JSON.stringify(removal)}\n`);
    fsyncSync(descriptor);
    closeSync(descriptor);
    descriptor = undefined;
    try {
      linkSync(staged, join(path, profileRemovalFileName(removal)));
    } catch (error) {
      // The same removal, recorded already.
      if (error?.code !== "EEXIST") throw error;
    }
    syncDirectory(path);
  } catch (error) {
    if (error instanceof BackendProfileError) throw error;
    fail("backend_profiles_removals_unwritable");
  } finally {
    if (descriptor !== undefined) closeSync(descriptor);
    try {
      retryWhileHeld(() => unlinkSync(staged));
    } catch {
      // Gone already, or never made.
    }
  }
}
