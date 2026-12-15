#!/usr/bin/env node
// Checks the commit that control-plane-macos-artifact.yml is asked to build.
// The build runs that commit's build scripts in a run on main, so it takes only
// a full commit SHA, never a branch, tag or short SHA that could name another
// commit by the time it is checked out, and only one that is the head of a
// branch of this repository: code that someone with write access pushed here,
// never a fork's commit. The input is never printed unless it passed.
import { execFileSync } from "node:child_process";
import { appendFileSync } from "node:fs";
import { pathToFileURL } from "node:url";

const FULL_SHA = /^[0-9a-f]{40}$/;

/** The input when it is a full lowercase commit SHA, or null. */
export function exactCommitSha(value) {
  return typeof value === "string" && FULL_SHA.test(value) ? value : null;
}

/**
 * Why the commit can't be built, or null when it can. `branchesWithHead`
 * lists the names of the repository's branches whose head is the commit; it is
 * asked only about a full SHA.
 */
export function commitRefusal(value, branchesWithHead) {
  const sha = exactCommitSha(value);
  if (!sha) {
    return "The sha input must be a full 40-character lowercase commit SHA, not a branch, tag or short SHA.";
  }
  let branches;
  try {
    branches = branchesWithHead(sha);
  } catch {
    return `GitHub could not list the branches whose head is ${sha}.`;
  }
  if (!Array.isArray(branches) || branches.length === 0) {
    return `${sha} is not the head of any branch of this repository.`;
  }
  return null;
}

const githubBranchesWithHead = (repository) => (sha) =>
  JSON.parse(
    execFileSync("gh", ["api", `repos/${repository}/commits/${sha}/branches-where-head`], {
      encoding: "utf8",
      stdio: ["ignore", "pipe", "ignore"],
    }),
  ).map((branch) => branch.name);

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const { GITHUB_OUTPUT, GITHUB_REPOSITORY, SHA } = process.env;
  const refusal = commitRefusal(SHA, githubBranchesWithHead(GITHUB_REPOSITORY));
  if (refusal) {
    console.error(`::error::${refusal}`);
    process.exit(1);
  }
  appendFileSync(GITHUB_OUTPUT, `sha=${SHA}\n`);
  console.log(`Building ${SHA}, the head of a branch of ${GITHUB_REPOSITORY}.`);
}
