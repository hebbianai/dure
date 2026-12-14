import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import {
  buildStorageHostPolicyPath,
  buildStoragePolicy,
} from "./build-storage-host.mjs";
import { GIB } from "./disk-space.mjs";

const buildStorageHostKind = (options) => buildStoragePolicy(options).kind;

const roots = [];
afterEach(() => {
  for (const root of roots.splice(0)) rmSync(root, { recursive: true, force: true });
});

/** A policy file path under a fresh directory, written only when given. */
function policyFile(contents) {
  const root = mkdtempSync(join(tmpdir(), "dure-build-host-"));
  roots.push(root);
  const path = join(root, "build-storage-host.json");
  if (contents !== undefined) writeFileSync(path, contents);
  return path;
}

describe("build storage host", () => {
  it("treats a machine that opts into nothing as personal", () => {
    expect(buildStorageHostKind({ environment: {}, policyPath: policyFile() }))
      .toBe("personal");
  });

  it("opts a host in through its policy file", () => {
    const shared = policyFile('{"host": "shared"}\n');
    expect(buildStorageHostKind({ environment: {}, policyPath: shared })).toBe("shared");
    const personal = policyFile('{"host": "personal"}');
    expect(buildStorageHostKind({ environment: {}, policyPath: personal })).toBe("personal");
  });

  it("lets DURE_SHARED_BUILD_HOST win over the policy file either way", () => {
    const shared = policyFile('{"host": "shared"}');
    expect(buildStorageHostKind({
      environment: { DURE_SHARED_BUILD_HOST: "0" }, policyPath: shared,
    })).toBe("personal");
    expect(buildStorageHostKind({
      environment: { DURE_SHARED_BUILD_HOST: "1" }, policyPath: policyFile(),
    })).toBe("shared");
    // An empty value is unset, as for every other Dure variable.
    expect(buildStorageHostKind({
      environment: { DURE_SHARED_BUILD_HOST: "" }, policyPath: shared,
    })).toBe("shared");
  });

  it("keeps a GitHub-hosted runner disposable whatever the host settings say", () => {
    expect(buildStorageHostKind({
      environment: { RUNNER_ENVIRONMENT: "github-hosted", DURE_SHARED_BUILD_HOST: "1" },
      policyPath: policyFile('{"host": "shared"}'),
    })).toBe("disposable");
    expect(buildStorageHostKind({
      environment: { RUNNER_ENVIRONMENT: "self-hosted" }, policyPath: policyFile(),
    })).toBe("personal");
  });

  it.each([
    ["not JSON", "shared"],
    ["an unknown host", '{"host": "team"}'],
    ["no host", "{}"],
    ["null", "null"],
  ])("refuses a policy file holding %s instead of guessing", (_, contents) => {
    const path = policyFile(contents);
    expect(() => buildStorageHostKind({ environment: {}, policyPath: path }))
      .toThrow(`the build host policy ${path} must hold {"host": "shared"} or {"host": "personal"}`);
  });

  it("refuses a policy path it cannot read", () => {
    const directory = policyFile();
    const path = join(directory, "..");
    expect(() => buildStorageHostKind({ environment: {}, policyPath: path }))
      .toThrow("could not read the build host policy");
  });

  it("refuses a DURE_SHARED_BUILD_HOST value other than 1 or 0", () => {
    expect(() => buildStorageHostKind({
      environment: { DURE_SHARED_BUILD_HOST: "yes" }, policyPath: policyFile(),
    })).toThrow("DURE_SHARED_BUILD_HOST must be 1 or 0");
  });

  it("reads the policy beside the reservations under the account's home", () => {
    expect(buildStorageHostPolicyPath("/Users/fixture"))
      .toBe(join("/Users/fixture", ".dure", "build-storage-host.json"));
  });
});

describe("build storage policy", () => {
  const personal = { environment: {}, policyPath: "/nonexistent/build-storage-host.json" };
  const shared = { ...personal, environment: { DURE_SHARED_BUILD_HOST: "1" } };

  it("keeps the shared host's floor, goal and reclamation for every class", () => {
    for (const buildClass of [undefined, "frontend", "full"]) {
      expect(buildStoragePolicy({ ...shared, buildClass })).toEqual({
        kind: "shared",
        floorBytes: 60 * GIB,
        goalBytes: 120 * GIB,
        reclaims: true,
        reserves: true,
        preservesCaches: false,
      });
    }
  });

  it("gives a personal machine a small floor and no automatic reclamation", () => {
    expect(buildStoragePolicy({ ...personal, buildClass: "frontend" })).toEqual({
      kind: "personal",
      floorBytes: 5 * GIB,
      goalBytes: 20 * GIB,
      reclaims: false,
      reserves: true,
      preservesCaches: false,
    });
    expect(buildStoragePolicy({ ...personal, buildClass: "full" })).toMatchObject({
      floorBytes: 10 * GIB, reclaims: false,
    });
  });

  it("replaces the floor with DURE_BUILD_FLOOR_GIB on any host", () => {
    const override = (base, value) => buildStoragePolicy({
      ...base, buildClass: "full",
      environment: { ...base.environment, DURE_BUILD_FLOOR_GIB: value },
    });
    expect(override(personal, "25")).toMatchObject({
      floorBytes: 25 * GIB, goalBytes: 25 * GIB, reclaims: false,
    });
    expect(override(shared, "0")).toMatchObject({
      floorBytes: 0, goalBytes: 120 * GIB, reclaims: true,
    });
    expect(override({ ...personal, environment: { RUNNER_ENVIRONMENT: "github-hosted" } }, "3"))
      .toMatchObject({ kind: "disposable", floorBytes: 3 * GIB, reserves: false });
  });

  it("records a request to preserve caches only for exactly 1", () => {
    for (const [value, preservesCaches] of [["1", true], ["0", false], ["true", false]]) {
      expect(buildStoragePolicy({
        ...shared, environment: { ...shared.environment, DURE_BUILD_PRESERVE_CACHES: value },
      }).preservesCaches).toBe(preservesCaches);
    }
  });

  it.each(["-1", "1.5", "10GiB", " 10", "123456"])(
    "refuses DURE_BUILD_FLOOR_GIB=%j",
    (value) => {
      expect(() => buildStoragePolicy({
        ...personal, environment: { DURE_BUILD_FLOOR_GIB: value },
      })).toThrow("DURE_BUILD_FLOOR_GIB must be a whole number of GiB");
    },
  );
});
