import { mkdtempSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { afterEach, describe, expect, it } from "vitest";
import {
  BACKEND_PROFILE_REMOVALS_FILE,
  MAX_PROFILE_REMOVALS,
  parseProfileRemovals,
  profileRemovalsSource,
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
  for (const root of roots.splice(0)) rmSync(root, { recursive: true, force: true });
});

function home() {
  const root = mkdtempSync(join(tmpdir(), "dure-profile-removals-"));
  roots.push(root);
  return root;
}

const recorded = (root) => parseProfileRemovals(readFileSync(join(root, BACKEND_PROFILE_REMOVALS_FILE), "utf8"));

describe("the record of removed backend profiles", () => {
  it("reads and refuses the shared records as this computer's backend does", () => {
    expect(parseProfileRemovals(JSON.stringify(shared.accepted.record))).toEqual(shared.accepted.removals);
    for (const { name, record, source } of shared.refused) {
      expect(() => parseProfileRemovals(source ?? JSON.stringify(record)), name).toThrow(
        expect.objectContaining({ code: "backend_profiles_removals_unreadable" }),
      );
    }
  });

  it("records a removal owner-only, in place of an earlier one of the same profile", () => {
    const root = home();
    recordProfileRemoval(root, "build-box", 5);
    recordProfileRemoval(root, "gpu-box", 6);
    recordProfileRemoval(root, "build-box", 9);
    expect(recorded(root)).toEqual([
      { profileId: "gpu-box", removedAtMs: 6 },
      { profileId: "build-box", removedAtMs: 9 },
    ]);
    expect(statSync(join(root, BACKEND_PROFILE_REMOVALS_FILE)).mode & 0o077).toBe(0);
  });

  it("refuses to record into a record it can't read or that is full, and leaves it as it was", () => {
    const unreadable = home();
    const path = join(unreadable, BACKEND_PROFILE_REMOVALS_FILE);
    writeFileSync(path, "{not a record", { mode: 0o600 });
    expect(() => recordProfileRemoval(unreadable, "build-box", 1)).toThrow(
      expect.objectContaining({ code: "backend_profiles_removals_unreadable" }),
    );
    expect(readFileSync(path, "utf8")).toBe("{not a record");
    // One another account could have written.
    const shared = home();
    writeFileSync(join(shared, BACKEND_PROFILE_REMOVALS_FILE), profileRemovalsSource([]), { mode: 0o644 });
    expect(() => recordProfileRemoval(shared, "build-box", 1)).toThrow(
      expect.objectContaining({ code: "backend_profiles_removals_unreadable" }),
    );

    const full = home();
    const removals = Array.from({ length: MAX_PROFILE_REMOVALS }, (_, at) => ({ profileId: `p${at}`, removedAtMs: at }));
    writeFileSync(join(full, BACKEND_PROFILE_REMOVALS_FILE), profileRemovalsSource(removals), { mode: 0o600 });
    expect(() => recordProfileRemoval(full, "build-box", 1)).toThrow(
      expect.objectContaining({ code: "backend_profiles_removals_full" }),
    );
    // One already waiting is replaced, which leaves room.
    recordProfileRemoval(full, "p0", 999);
    expect(recorded(full)).toHaveLength(MAX_PROFILE_REMOVALS);
  });
});
