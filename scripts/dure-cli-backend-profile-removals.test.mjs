import { chmodSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { afterEach, describe, expect, it } from "vitest";
import {
  BACKEND_PROFILE_REMOVALS_DIRECTORY,
  MAX_PROFILE_REMOVALS,
  parseProfileRemoval,
  profileRemovalFileName,
  recordProfileRemoval,
} from "../cli/lib/backend-profile-removals.mjs";

// The cases this computer's backend's reader
// (crates/dure-app/backend-client/src/profile_removals.rs) is held to as well.
const shared = JSON.parse(
  readFileSync(
    fileURLToPath(
      new URL("../crates/dure-app/backend-client/testdata/backend-profile-removals.json", import.meta.url),
    ),
    "utf8",
  ),
);

const roots = [];
afterEach(() => {
  for (const root of roots.splice(0)) {
    chmodSync(root, 0o700);
    rmSync(root, { recursive: true, force: true });
  }
});

function home() {
  const root = mkdtempSync(join(tmpdir(), "dure-profile-removals-"));
  roots.push(root);
  return root;
}

const directoryOf = (root) => join(root, BACKEND_PROFILE_REMOVALS_DIRECTORY);
const recorded = (root) =>
  readdirSync(directoryOf(root))
    .sort()
    .map((name) => parseProfileRemoval(name, readFileSync(join(directoryOf(root), name), "utf8")));
const unreadable = expect.objectContaining({ code: "backend_profiles_removals_unreadable" });

describe("the record of removed backend profiles", () => {
  it("reads and refuses the shared entries as this computer's backend does", () => {
    for (const { fileName, entry, removal } of shared.accepted) {
      expect(parseProfileRemoval(fileName, JSON.stringify(entry))).toEqual(removal);
    }
    for (const { name, fileName, entry, source } of shared.refused) {
      expect(() => parseProfileRemoval(fileName, source ?? JSON.stringify(entry)), name).toThrow(unreadable);
    }
  });

  it("records each removal as a file of its own in an owner-only directory, leaving nothing half written", () => {
    const root = home();
    recordProfileRemoval(root, "build-box", 5);
    recordProfileRemoval(root, "gpu-box", 6);
    recordProfileRemoval(root, "build-box", 9);
    // The same removal again is the one recorded.
    recordProfileRemoval(root, "build-box", 9);
    expect(recorded(root)).toEqual([
      { profileId: "build-box", removedAtMs: 5 },
      { profileId: "build-box", removedAtMs: 9 },
      { profileId: "gpu-box", removedAtMs: 6 },
    ]);
    expect(statSync(directoryOf(root)).mode & 0o777).toBe(0o700);
    const entry = join(directoryOf(root), profileRemovalFileName({ profileId: "gpu-box", removedAtMs: 6 }));
    expect(statSync(entry).mode & 0o077).toBe(0);
    expect(readdirSync(root).filter((name) => name.endsWith(".tmp"))).toEqual([]);
  });

  it("refuses to record into a record it can't read or that is full, and leaves it as it was", () => {
    // An entry that isn't a removal.
    const spoiled = home();
    mkdirSync(directoryOf(spoiled), { mode: 0o700 });
    writeFileSync(join(directoryOf(spoiled), "build-box-1.json"), "{not a removal", { mode: 0o600 });
    expect(() => recordProfileRemoval(spoiled, "gpu-box", 2)).toThrow(unreadable);
    expect(readdirSync(directoryOf(spoiled))).toEqual(["build-box-1.json"]);
    // A directory another account could write into.
    const open = home();
    mkdirSync(directoryOf(open), { mode: 0o700 });
    chmodSync(directoryOf(open), 0o755);
    expect(() => recordProfileRemoval(open, "gpu-box", 2)).toThrow(unreadable);
    // A file where the directory should be.
    const file = home();
    writeFileSync(directoryOf(file), "x", { mode: 0o600 });
    expect(() => recordProfileRemoval(file, "gpu-box", 2)).toThrow(unreadable);

    const full = home();
    for (let at = 0; at < MAX_PROFILE_REMOVALS; at += 1) recordProfileRemoval(full, `p${at}`, at);
    expect(() => recordProfileRemoval(full, "build-box", 1)).toThrow(
      expect.objectContaining({ code: "backend_profiles_removals_full" }),
    );
    expect(readdirSync(directoryOf(full))).toHaveLength(MAX_PROFILE_REMOVALS);
  });
});
