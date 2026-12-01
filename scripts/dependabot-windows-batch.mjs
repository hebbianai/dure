#!/usr/bin/env node
// Starts the Windows desktop installer once for every open Dependabot pull
// request that touches its paths and has no build of its head yet. Dependabot
// pull requests skip that workflow when they open or update
// (windows-desktop.yml), so a batch of bumps no longer crowds the hosted macOS
// runners during the day (#836); the nightly Dependabot batch workflow runs this.
// Each build is dispatched on the pull request's branch, so its result shows
// on the pull request, and its macOS job waits its turn like other pull
// request work.
import { execFileSync } from "node:child_process";
import { appendFileSync } from "node:fs";
import { gitHubApi } from "./lib/github-api.mjs";

const WORKFLOW = "windows-desktop.yml";
const DEPENDABOT = "dependabot[bot]";
// A run of the head that was skipped or cancelled built nothing.
const UNBUILT = new Set(["skipped", "cancelled"]);

/** Whether one Dependabot pull request needs its Windows build started, and why. */
export function windowsBuildPlan(pullRequest, runs) {
  // The workflow's pull request trigger filters by path, so a pull request run
  // exists only for a pull request that touches the installer's paths.
  if (!runs.some((run) => run.event === "pull_request")) {
    return { start: false, reason: "does not touch the Windows installer's paths" };
  }
  const head = pullRequest.head.sha;
  if (runs.some((run) => run.head_sha === head && !UNBUILT.has(run.conclusion))) {
    return { start: false, reason: "already has a Windows installer build of its head" };
  }
  return { start: true, reason: "has no Windows installer build of its head" };
}

/**
 * Plans and starts the batch through `api(route)` and `dispatch(branch)`.
 * Returns the step summary and how many pull requests failed; one failure
 * does not stop the others.
 */
export function runDependabotWindowsBatch({ api, dispatch, repository }) {
  const pulls = api(`repos/${repository}/pulls?state=open&per_page=100`);
  if (!Array.isArray(pulls)) throw new Error("the open pull request listing is incomplete");
  const dependabot = pulls.filter((pull) => pull.user?.login === DEPENDABOT);
  const lines = ["### Dependabot Windows installer batch", ""];
  if (dependabot.length === 0) lines.push("No Dependabot pull request is open.");
  let failures = 0;
  for (const pull of dependabot) {
    const entry = `[#${pull.number}](${pull.html_url}) \`${pull.head.ref}\``;
    try {
      const runs = api(
        `repos/${repository}/actions/workflows/${WORKFLOW}/runs?branch=${encodeURIComponent(pull.head.ref)}&per_page=20`,
      )?.workflow_runs;
      if (!Array.isArray(runs)) throw new Error("its Windows installer runs are unreadable");
      const plan = windowsBuildPlan(pull, runs);
      if (plan.start) dispatch(pull.head.ref);
      lines.push(`- ${entry} ${plan.reason}: ${plan.start ? "started" : "nothing to start"}.`);
    } catch (error) {
      failures += 1;
      lines.push(`- ${entry} failed: ${error instanceof Error ? error.message : String(error)}`);
    }
  }
  return { summary: `${lines.join("\n")}\n`, failures };
}

function dispatchOn(repository) {
  return (branch) =>
    execFileSync("gh", ["workflow", "run", WORKFLOW, "--repo", repository, "--ref", branch], {
      stdio: ["ignore", "ignore", "pipe"],
    });
}

if (import.meta.main) {
  try {
    const repository = process.env.GITHUB_REPOSITORY;
    if (!repository || process.argv.length > 2) {
      throw new Error("Usage: GITHUB_REPOSITORY=<owner>/<name> node scripts/dependabot-windows-batch.mjs");
    }
    const { summary, failures } = runDependabotWindowsBatch({
      api: gitHubApi,
      dispatch: dispatchOn(repository),
      repository,
    });
    console.log(summary);
    if (process.env.GITHUB_STEP_SUMMARY) appendFileSync(process.env.GITHUB_STEP_SUMMARY, summary);
    if (failures > 0) process.exitCode = 1;
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    process.exitCode = 1;
  }
}
