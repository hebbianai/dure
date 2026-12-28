import { chmodSync, linkSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, statSync, utimesSync, writeFileSync } from "node:fs";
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

  const stagingName = ".backend-profile-removal-12345678-1234-4abc-8123-123456789abc.tmp";
  function linkedRemoval({ name = stagingName, elsewhere = false, age = 120_000 } = {}) {
    const root = home();
    recordProfileRemoval(root, "build-box", 1);
    const path = join(directoryOf(root), "build-box-1.json");
    const staged = join(elsewhere ? home() : root, name);
    linkSync(path, staged);
    const written = new Date(Date.now() - age);
    utimesSync(staged, written, written);
    return { root, path, staged };
  }

  it("recovers a Windows removal staged in Dure home before recording another", () => {
    const { root, path } = linkedRemoval();
    recordProfileRemoval(root, "gpu-box", 2, { platform: "win32" });
    expect(readdirSync(root)).not.toContain(stagingName);
    expect(statSync(path).nlink).toBe(1);
    expect(recorded(root)).toEqual([
      { profileId: "build-box", removedAtMs: 1 },
      { profileId: "gpu-box", removedAtMs: 2 },
    ]);
  });

  it.skipIf(process.platform === "win32")("reads a Linux removal with two names without unlinking either", () => {
    for (const age of [0, 120_000]) {
      const { root, staged } = linkedRemoval({ age });
      recordProfileRemoval(root, "gpu-box", 2, { platform: "linux" });
      expect(statSync(staged).nlink).toBe(2);
      expect(recorded(root)).toHaveLength(2);
    }
  });

  it.each([
    ["a different folder", { elsewhere: true }],
    ["a different publisher", { name: stagingName.replace("profile-removal", "profiles") }],
    ["a recent file", { age: 0 }],
  ])("refuses a Windows removal with a second name from %s", (_, options) => {
    const { root, staged } = linkedRemoval(options);
    expect(() => recordProfileRemoval(root, "gpu-box", 2, { platform: "win32" })).toThrow(unreadable);
    expect(statSync(staged).nlink).toBe(2);
    expect(recorded(root)).toHaveLength(1);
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
