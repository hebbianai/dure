// The repository's disk reclaimer and the product's storage inspection
// (dure-git-checkout) each find a checkout's build output. Both answer the same
// shared cases, so `pnpm disk:status` and `dure storage` count the same folders.

import { mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, symlinkSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, relative } from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import { discoverBuildOutputs } from "./lib/disk-reclaim.mjs";

const vectors = JSON.parse(
  readFileSync(
    new URL("../crates/dure-app/git-checkout/test-vectors/build-output-v1.json", import.meta.url),
    "utf8",
  ),
);

const roots = [];

afterEach(() => {
  for (const root of roots.splice(0)) rmSync(root, { recursive: true, force: true });
});

describe("build output discovery shared with dure-git-checkout", () => {
  it("reads schema version 1", () => {
    expect(vectors.schemaVersion).toBe(1);
  });

  for (const testCase of vectors.cases) {
    it(testCase.name, () => {
      const root = realpathSync(mkdtempSync(join(tmpdir(), "build-output-contract-")));
      roots.push(root);
      for (const directory of testCase.directories) {
        mkdirSync(join(root, directory), { recursive: true });
      }
      for (const [link, target] of testCase.symlinks ?? []) {
        symlinkSync(join(root, target), join(root, link));
      }
      const found = discoverBuildOutputs(root)
        .map((path) => relative(root, path))
        .sort();
      expect(found).toEqual([...testCase.buildOutputs].sort());
    });
  }
});
