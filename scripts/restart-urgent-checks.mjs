#!/usr/bin/env node
// Starts a pull request's public checks again when it gets the urgent label while
// they stand in the line for hosted macOS runners (urgent-pull-request.yml). A
// run in the line has no runner, so it can't read the label itself; a new attempt
// reads it before it joins a line. Its other checks run again too, which is the
// price of an urgent fix.
import { execFileSync } from "node:child_process";
import { setTimeout as delay } from "node:timers/promises";
import { latestRunJobs } from "./lib/ci-queue-wait.mjs";
import { gitHubApi } from "./lib/github-api.mjs";
import { TURN_JOB_NAME } from "./lib/hosted-macos-line.mjs";
import { newestPullRequestRun, restartRun } from "./lib/pull-request-runs.mjs";

const WORKFLOW = "public-repository.yml";
const POLL_MS = 5_000;
// The jobs in front of the line take about a minute. The cancellation has its
// own wait (STOP_LIMIT_MS in lib/pull-request-runs.mjs).
export const WAIT_LIMIT_MS = 5 * 60_000;
const ATTEMPTS = WAIT_LIMIT_MS / POLL_MS;

/**
 * What to do about a run with these jobs: "restart" while it stands in the line
 * without a runner, "look again" while it is not decided, else "nothing": it is
 * at the front and reads the label itself, or it had its turn or needs none.
 */
export function restartPlan({ run, jobs }) {
  if (!run || run.status === "completed") return "nothing";
  const turn = jobs.filter((job) => job.name === TURN_JOB_NAME || job.name.startsWith(`${TURN_JOB_NAME} / `));
  const waiting = turn.find((job) => job.name.endsWith(" / Wait for its turn"));
  if (waiting) return waiting.status === "pending" ? "restart" : "nothing";
  return turn.some((job) => job.conclusion === "skipped") ? "nothing" : "look again";
}

/** Restarts the pull request's checks when they need it; resolves with what it did. */
export async function restartUrgentChecks({ api, gh, repository, pullRequest, sleep = delay }) {
  const headNow = () => api(`repos/${repository}/pulls/${pullRequest}`).head.sha;
  const head = headNow();
  const newest = () => newestPullRequestRun({ api, repository, workflow: WORKFLOW, head });
  const until = async (done) => {
    for (let attempt = 0; attempt < ATTEMPTS; attempt += 1) {
      const result = done();
      if (result) return result;
      await sleep(POLL_MS);
    }
    return null;
  };

  const plan = await until(() => {
    const run = newest();
    const next = restartPlan({ run, jobs: run ? latestRunJobs(api, repository, run.id) : [] });
    return next === "look again" ? null : { run, next };
  });
  if (!plan) throw new Error("the checks did not reach the line in time; start them again by hand");
  if (plan.next === "nothing") return "Its checks don't stand in the line, so nothing was restarted.";
  // A push in the meantime started checks that read the label themselves.
  const outcome = await restartRun({ api, gh, repository, run: plan.run, stillCurrent: () => headNow() === head, sleep });
  return outcome === "restarted"
    ? `Started ${plan.run.html_url} again, so that it reads the label.`
    : "A newer push has started its own checks, so the old ones stay cancelled.";
}

if (import.meta.main) {
  const { GITHUB_REPOSITORY: repository, PULL_REQUEST: pullRequest } = process.env;
  if (!repository || !/^[1-9]\d*$/.test(pullRequest ?? "") || process.argv.length > 2) {
    console.error("Usage: GITHUB_REPOSITORY=<owner>/<name> PULL_REQUEST=<number> node scripts/restart-urgent-checks.mjs");
    process.exit(1);
  }
  console.log(
    await restartUrgentChecks({
      api: gitHubApi,
      gh: (args) => execFileSync("gh", args, { stdio: ["ignore", "inherit", "inherit"] }),
      repository,
      pullRequest,
    }),
  );
}
