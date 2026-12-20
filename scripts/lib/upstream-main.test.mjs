import { execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { afterEach, describe, expect, test } from "vitest";
import { withoutLocalGitOverrides } from "./git-environment.mjs";
import { fixtureGitArguments } from "./git-test-fixture.mjs";
import {
  upstreamForkPoint,
  upstreamMainRef,
  upstreamMainTip,
  upstreamRemoteCandidates,
} from "./upstream-main.mjs";

const UPSTREAM_URL = "https://github.com/hebbianai/dure.git";
const FORK_URL = "https://github.com/contributor/dure.git";
const temporaryDirectories = [];

afterEach(() => {
  for (const directory of temporaryDirectories.splice(0)) {
    fs.rmSync(directory, { force: true, recursive: true });
  }
});

function repository() {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-upstream-main-"));
  temporaryDirectories.push(root);
  const git = (...args) =>
    execFileSync("git", fixtureGitArguments(...args), {
      cwd: root,
      encoding: "utf8",
      env: withoutLocalGitOverrides(),
    }).trim();
  git("init", "--initial-branch=main");
  git("config", "user.name", "Upstream Test");
  git("config", "user.email", "upstream@example.invalid");
  const commit = (message) => {
    git("commit", "--allow-empty", "-m", message);
    return git("rev-parse", "HEAD");
  };
  // A remote whose main was fetched, without a network: the remote-tracking
  // ref is written directly.
  const addRemote = (name, url, sha) => {
    git("remote", "add", name, url);
    if (sha) git("update-ref", `refs/remotes/${name}/main`, sha);
  };
  return { root, git, commit, addRemote };
}

describe("upstream main", () => {
  test("prefers remotes of the upstream repository, then origin", () => {
    expect(
      upstreamRemoteCandidates([
        { name: "origin", url: FORK_URL },
        { name: "upstream", url: UPSTREAM_URL },
      ]),
    ).toEqual(["upstream", "origin"]);
    expect(
      upstreamRemoteCandidates([
        { name: "mirror", url: "git@github.com:HebbianAI/dure.git" },
        { name: "origin", url: FORK_URL },
        { name: "canonical", url: "ssh://git@github.com:22/hebbianai/dure/" },
        { name: "upstream", url: "https://user@github.com/hebbianai/dure" },
        { name: "port443", url: "ssh://git@ssh.github.com:443/hebbianai/dure.git" },
        { name: "www", url: "https://www.github.com/hebbianai/dure" },
      ]),
    ).toEqual(["upstream", "canonical", "mirror", "port443", "www", "origin"]);
    expect(
      upstreamRemoteCandidates([{ name: "origin", url: "github.com:hebbianai/dure" }]),
    ).toEqual(["origin"]);
  });

  test("does not take a similar URL for the upstream repository", () => {
    expect(
      upstreamRemoteCandidates([
        { name: "upstream", url: "https://github.com/hebbianai/dure-extra.git" },
        { name: "lookalike", url: "https://example.com/github.com/hebbianai/dure" },
        { name: "nested", url: "https://github.com/someone/hebbianai/dure" },
      ]),
    ).toEqual([]);
  });

  test("reads the first candidate that has a fetched main", () => {
    const { root, commit, addRemote } = repository();
    const head = commit("base");
    addRemote("origin", FORK_URL, head);
    addRemote("upstream", UPSTREAM_URL, null);
    expect(upstreamMainRef(root)).toBe("refs/remotes/origin/main");

    const other = repository();
    const otherHead = other.commit("base");
    other.addRemote("origin", FORK_URL, otherHead);
    other.addRemote("upstream", UPSTREAM_URL, otherHead);
    expect(upstreamMainRef(other.root)).toBe("refs/remotes/upstream/main");
  });

  test("finds where HEAD left the upstream main, not the main tip", () => {
    const { root, git, commit, addRemote } = repository();
    const forkPoint = commit("fork point");
    const movedMain = commit("main moved on");
    git("reset", "--hard", forkPoint);
    commit("the change");
    addRemote("upstream", UPSTREAM_URL, movedMain);
    addRemote("origin", FORK_URL, forkPoint);

    expect(upstreamForkPoint(root)).toEqual({
      ref: "refs/remotes/upstream/main",
      sha: forkPoint,
    });
    expect(upstreamMainTip(root)).toEqual({
      ref: "refs/remotes/upstream/main",
      sha: movedMain,
    });

    // A local branch with the remote ref's short name does not stand in for it.
    git("branch", "upstream/main", "HEAD");
    expect(upstreamForkPoint(root)).toEqual({
      ref: "refs/remotes/upstream/main",
      sha: forkPoint,
    });
  });

  test("says why there is no fork point", () => {
    const { root, git, commit, addRemote } = repository();
    commit("base");
    for (const find of [upstreamForkPoint, upstreamMainTip]) {
      expect(find(root)).toEqual({
        sha: null,
        reason: "no fetched main of a hebbianai/dure remote or of origin",
      });
    }

    // A root commit of its own: no parent, so no history in common with HEAD.
    const unrelated = git("commit-tree", git("write-tree"), "-m", "unrelated");
    addRemote("upstream", UPSTREAM_URL, unrelated);
    expect(upstreamForkPoint(root)).toEqual({
      sha: null,
      reason: "HEAD shares no fetched history with refs/remotes/upstream/main",
    });
  });
});
