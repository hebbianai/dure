import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { withoutLocalGitOverrides } from "./git-environment.mjs";
import { isIntegrated, trialMerge } from "./git-integration.mjs";
import { fixtureGitArguments } from "./git-test-fixture.mjs";

let repository;

function git(...args) {
  return execFileSync("git", fixtureGitArguments(...args), {
    cwd: repository,
    encoding: "utf8",
    env: withoutLocalGitOverrides(process.env),
    stdio: ["ignore", "pipe", "pipe"],
  }).trim();
}

function commit(path, text, message) {
  writeFileSync(join(repository, path), text);
  git("add", path);
  git("commit", "-m", message);
  return git("rev-parse", "HEAD");
}

beforeEach(() => {
  repository = mkdtempSync(join(tmpdir(), "git-integration-"));
  git("init", "--initial-branch=main");
  git("config", "user.email", "test@example.test");
  git("config", "user.name", "Git Integration Test");
  commit("shared", "original\n", "base");
  git("switch", "-c", "worker");
  commit("shared", "worker\n", "worker edit");
  git("switch", "main");
});

afterEach(() => {
  rmSync(repository, { force: true, recursive: true });
});

describe("isIntegrated", () => {
  it("counts an ancestor of the target as integrated", () => {
    commit("other", "later\n", "later main work");
    git("branch", "--force", "worker", "main~1");

    expect(isIntegrated(repository, "worker", "main")).toBe(true);
  });

  it("counts a branch whose changes the target already carries", () => {
    commit("shared", "worker\n", "squash");
    commit("other", "later\n", "unrelated main work");

    expect(isIntegrated(repository, "worker", "main")).toBe(true);
  });

  it("does not count a branch whose lines the target later changed again", () => {
    commit("shared", "worker\n", "squash");
    commit("shared", "rewritten\n", "later edit of the same line");

    expect(isIntegrated(repository, "worker", "main")).toBe(false);
  });

  it("does not count a branch with changes the target lacks", () => {
    commit("other", "main\n", "main work");

    expect(isIntegrated(repository, "worker", "main")).toBe(false);
  });

  it("answers false when Git cannot compare the two", () => {
    expect(isIntegrated(repository, "worker", "origin/main")).toBe(false);
    expect(isIntegrated(repository, "missing", "main")).toBe(false);

    git("switch", "--orphan", "unrelated");
    expect(isIntegrated(repository, "HEAD", "main")).toBe(false);
    commit("shared", "worker\n", "unrelated root");
    expect(isIntegrated(repository, "unrelated", "main")).toBe(false);
  });
});

describe("trialMerge", () => {
  it("reports the merged and target trees when merging would change the target", () => {
    commit("other", "main\n", "main work");

    const merge = trialMerge(repository, "worker", "main");

    expect(merge).toEqual({
      status: "diverged",
      tree: expect.stringMatching(/^[0-9a-f]{40,64}$/),
      targetTree: git("rev-parse", "main^{tree}"),
    });
    expect(merge.tree).not.toBe(merge.targetTree);
  });

  it("reports a conflict as a failure with Git's own detail", () => {
    commit("shared", "main\n", "competing edit");

    const merge = trialMerge(repository, "worker", "main");

    expect(merge.status).toBe("failed");
    expect(merge.detail).toMatch(/CONFLICT/);
  });

  it("leaves the worktree, index and refs untouched", () => {
    commit("shared", "worker\n", "squash");
    const before = [git("rev-parse", "HEAD"), git("status", "--porcelain")];

    expect(trialMerge(repository, "worker", "main")).toEqual({
      status: "integrated",
      tree: git("rev-parse", "main^{tree}"),
    });
    expect([git("rev-parse", "HEAD"), git("status", "--porcelain")]).toEqual(
      before,
    );
  });
});
