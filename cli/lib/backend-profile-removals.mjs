// The record of backend profiles taken out of the catalog
// (backend-profile-removals.json, beside backend-profiles.json, #2202).
// `dure profiles remove` adds each profile before it goes; this computer's
// backend drops the consents and relays given for it, then takes out what it
// handled. A profile added again under the same ID, pointing where it did and
// pinning what it did, so starts with none, even while that backend is down.
// It holds profile IDs and times only. Its format is the Rust reader's
// (crates/dure-app/backend-client/src/profile_removals.rs), and both are held
// to the cases in crates/dure-app/backend-client/testdata/backend-profile-removals.json.
import { join } from "node:path";
import { isDureBackendProfileIdV1 } from "./contracts/protocol-identity.mjs";
import { BackendProfileError } from "./backend-profiles.mjs";
import { replaceOwnerStateFile } from "./local-backend.mjs";
import { readOwnerFile } from "./owner-file-read.mjs";

export const BACKEND_PROFILE_REMOVALS_FILE = "backend-profile-removals.json";
const KIND = "dure.backend_profile_removals";
/** At most this many removals wait to be handled: more is refused, never dropped. */
export const MAX_PROFILE_REMOVALS = 256;
const MAX_RECORD_BYTES = 64 * 1024;
const WRITE_ATTEMPTS = 3;

function fail(code) {
  throw new BackendProfileError(code);
}

const exactKeys = (value, keys) =>
  value !== null && typeof value === "object" && !Array.isArray(value) &&
  Object.keys(value).length === keys.length && keys.every((key) => Object.hasOwn(value, key));

/** The removals `source` records; refused as unreadable otherwise. */
export function parseProfileRemovals(source) {
  let record;
  try {
    record = JSON.parse(source);
  } catch {
    fail("backend_profiles_removals_unreadable");
  }
  const ids = new Set();
  const sound =
    exactKeys(record, ["schemaVersion", "kind", "removals"]) &&
    record.schemaVersion === 1 &&
    record.kind === KIND &&
    Array.isArray(record.removals) &&
    record.removals.length <= MAX_PROFILE_REMOVALS &&
    record.removals.every(
      (removal) =>
        exactKeys(removal, ["profileId", "removedAtMs"]) &&
        isDureBackendProfileIdV1(removal.profileId) &&
        Number.isSafeInteger(removal.removedAtMs) &&
        removal.removedAtMs >= 0 &&
        !ids.has(removal.profileId) &&
        ids.add(removal.profileId),
    );
  if (!sound) fail("backend_profiles_removals_unreadable");
  return record.removals.map(({ profileId, removedAtMs }) => ({ profileId, removedAtMs }));
}

export function profileRemovalsSource(removals) {
  return `${JSON.stringify({ schemaVersion: 1, kind: KIND, removals }, null, 2)}\n`;
}

/**
 * Records that profile `profileId` is taken out of the catalog in Dure home
 * `root`, before it goes: in place of an earlier removal of the same ID,
 * which the backend hasn't handled yet. A record that can't be read or is
 * full refuses the removal, which then changes nothing.
 */
export function recordProfileRemoval(root, profileId, nowMs = Date.now()) {
  const path = join(root, BACKEND_PROFILE_REMOVALS_FILE);
  for (let attempt = 1; ; attempt += 1) {
    let source;
    try {
      source = readOwnerFile(path, MAX_RECORD_BYTES);
    } catch {
      fail("backend_profiles_removals_unreadable");
    }
    const removals = source === null ? [] : parseProfileRemovals(source);
    const next = [
      ...removals.filter((removal) => removal.profileId !== profileId),
      { profileId, removedAtMs: nowMs },
    ];
    if (next.length > MAX_PROFILE_REMOVALS) fail("backend_profiles_removals_full");
    try {
      replaceOwnerStateFile(path, profileRemovalsSource(next), source);
      return;
    } catch (error) {
      if (error?.code !== "local_backend_catalog_changed" || attempt === WRITE_ATTEMPTS) throw error;
    }
  }
}
