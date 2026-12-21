import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import {
  validBranch,
  validWorktree,
  worktreeDirectoryName,
} from "../cli/lib/contracts/agent-spawn-worktree.mjs";

// dure-app's worktree.rs tests read the same table, so the native and the
// CLI/frontend rules cannot drift apart without one side failing.
const vectors = JSON.parse(
  readFileSync(new URL("../crates/dure-app/testdata/worktree-names-v1.json", import.meta.url), "utf8"),
);

describe("agent spawn worktree names", () => {
  it("reads the shared table", () => {
    expect(vectors.schemaVersion).toBe(1);
    expect(vectors.cases.length).toBeGreaterThan(0);
  });

  it.each(vectors.cases)("$case", ({ branch, validBranch: valid, directoryName }) => {
    expect(validBranch(branch)).toBe(valid);
    expect(worktreeDirectoryName(branch)).toBe(directoryName);
    expect(
      validWorktree({ kind: "dedicated", base_commit_sha: "a".repeat(40), branch }),
    ).toBe(valid);
  });

  it("refuses a branch that is not a string", () => {
    for (const branch of [undefined, null, 1, ["main"]]) expect(validBranch(branch)).toBe(false);
  });
});

it("reads a cloud checkout only on a saved Run", () => {
  const cloud = { kind: "cloud", environmentId: "ws~asenvcfg_sample" };
  expect(validWorktree({ kind: "cloud" })).toBe(true);
  expect(validWorktree(cloud)).toBe(true);
  expect(validWorktree(cloud, { allowUnresolvedBase: true })).toBe(false);
  for (const environmentId of ["", "--flag", "https://example.com", "a".repeat(257)]) {
    expect(validWorktree({ ...cloud, environmentId })).toBe(false);
  }
});
