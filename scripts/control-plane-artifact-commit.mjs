#!/usr/bin/env node
// Checks the commit that control-plane-macos-artifact.yml is asked to build.
// A run builds the head of the ref it was dispatched on, in that ref's cache
// scope: the commit's build scripts run with the job's Actions runtime token,
// so a branch's build can then write only that branch's caches, never main's.
// The sha input must therefore be a full lowercase commit SHA (never a branch,
// tag or short SHA) and the very commit the run was dispatched at
// (GITHUB_SHA). The input is never printed unless it passed.
import { appendFileSync } from "node:fs";
import { pathToFileURL } from "node:url";

const FULL_SHA = /^[0-9a-f]{40}$/;

/** The input when it is a full lowercase commit SHA, or null. */
export function exactCommitSha(value) {
  return typeof value === "string" && FULL_SHA.test(value) ? value : null;
}

/** Why the commit can't be built in a run dispatched at `dispatchedSha`, or null when it can. */
export function commitRefusal(value, dispatchedSha) {
  const sha = exactCommitSha(value);
  if (!sha) {
    return "The sha input must be a full 40-character lowercase commit SHA, not a branch, tag or short SHA.";
  }
  const dispatched = exactCommitSha(dispatchedSha);
  if (sha !== dispatched) {
    return `${sha} is not the commit this run was dispatched at${dispatched ? ` (${dispatched})` : ""}. ` +
      "Dispatch it with --ref set to the branch whose head it is.";
  }
  return null;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const { GITHUB_OUTPUT, GITHUB_SHA, SHA } = process.env;
  const refusal = commitRefusal(SHA, GITHUB_SHA);
  if (refusal) {
    console.error(`::error::${refusal}`);
    process.exit(1);
  }
  appendFileSync(GITHUB_OUTPUT, `sha=${SHA}\n`);
  console.log(`Building ${SHA}, the commit this run was dispatched at.`);
}
