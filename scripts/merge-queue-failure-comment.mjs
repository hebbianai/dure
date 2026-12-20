#!/usr/bin/env node
// Says on a pull request why main's merge queue gave it back. When the public
// checks of an entry fail, GitHub takes the pull request out of the queue and
// says nothing on its page, and an author without write access can neither
// rerun the jobs nor queue it again. merge-queue-failure-comment.yml runs this
// from the default branch for every failed merge queue run of the public
// checks:
//
//   GITHUB_REPOSITORY=<owner>/<name> RUN_ID=<run> node scripts/merge-queue-failure-comment.mjs
//
// It comments only when the queue took the pull request out for this run's
// commit, once per run. A run of an entry that GitHub replaced before it failed
// says nothing about the pull request, which then stands in the queue again. A
// change that does not compile cancels its own run (stop-early in
// public-repository.yml), so a cancelled run counts once one of its jobs failed.
import { execFileSync } from "node:child_process";
import { setTimeout as delay } from "node:timers/promises";
import { latestRunJobs } from "./lib/ci-queue-wait.mjs";
import { gitHubApi, gitHubGraphql } from "./lib/github-api.mjs";
import { lastQueueRemoval, mergeQueueEntryPullRequest, readQueueState } from "./lib/main-merge-queue.mjs";

// GitHub records the removal a few seconds after the run ends (14 s for #1868).
// A maintainer's removal carries the entry's commit as well, and is theirs to explain.
export const LOOKS = 8;
export const LOOK_MS = 15_000;
const PASSED = new Set(["success", "skipped", "neutral"]);
// Fails in every cancelled queue run, whatever the reason.
const REQUIRED_JOB = "Public repository checks";
const failedItself = (job) => !PASSED.has(job.conclusion) && job.conclusion !== "cancelled" && job.name !== REQUIRED_JOB;
// Who writes with the workflow's token.
const BOT = "github-actions[bot]";
const marker = (runId) => `<!-- merge-queue-run ${runId} -->`;
// A job's name comes from the workflow of the entry's commit, so it is shown as
// code: no link, mention or formatting of its own.
const asCode = (text) => `\`${String(text).replace(/[`\r\n]/g, "").slice(0, 200)}\``;

/** The comment for a run whose entry the queue took out. */
export function removalComment({ run, jobs, reason }) {
  // A job that was cancelled because another failed says nothing about the change.
  const failed = jobs.some(failedItself)
    ? jobs.filter((job) => failedItself(job) || (job.name === REQUIRED_JOB && !PASSED.has(job.conclusion)))
    : jobs.filter((job) => !PASSED.has(job.conclusion));
  const why = reason ? ` (${String(reason).replaceAll("_", " ")})` : "";
  return [
    marker(run.id),
    `The merge queue gave this pull request back${why}: its [checks](${run.html_url}) on top of the latest \`main\` failed.`,
    "",
    ...(failed.length > 0
      ? failed.map((job) => `- ${asCode(job.name)}: ${job.conclusion} ([log](${job.html_url}))`)
      : ["- No job of the run reports a failure; the run's page says what happened."]),
    "",
    "Fix what failed and push, or merge `main` into the branch if it conflicts; a maintainer then queues it again. " +
      "If a job failed for a reason outside this change, say so in a comment, and a maintainer queues it again as it is.",
  ].join("\n");
}

/** Comments on the pull request of a failed merge queue run when the queue took it out. Resolves with what it did. */
export async function commentOnRemoval({ api, graphql, gh, repository, runId, sleep = delay }) {
  const run = api(`repos/${repository}/actions/runs/${runId}`);
  const number = run.event === "merge_group" ? mergeQueueEntryPullRequest(run.head_branch) : null;
  if (!number) return `Run ${runId} is no entry of main's merge queue.`;
  const jobs = latestRunJobs(api, repository, run.id);
  if (run.conclusion === "cancelled" && !jobs.some(failedItself)) return `Run ${runId} was cancelled before one of its jobs failed.`;
  let removal = null;
  for (let look = 1; look <= LOOKS && !removal; look += 1) {
    const pull = readQueueState({ graphql, repository, number });
    if (pull.state !== "OPEN") return `#${number} is ${pull.state.toLowerCase()}.`;
    const last = lastQueueRemoval(pull);
    if (last?.beforeCommit?.oid === run.head_sha && last.reason !== "manual") removal = last;
    else if (look < LOOKS) await sleep(LOOK_MS);
  }
  if (!removal) return `The merge queue did not take #${number} out for run ${runId}.`;
  const comments = api(`repos/${repository}/issues/${number}/comments?per_page=100&since=${run.created_at}`);
  // Only this workflow's own comment counts: anybody can write the marker.
  const said = comments.some((comment) => comment.user?.login === BOT && comment.body?.includes(marker(run.id)));
  if (said) return `#${number} has the comment for run ${runId}.`;
  const body = removalComment({ run, jobs, reason: removal.reason });
  gh(["api", "--method", "POST", `repos/${repository}/issues/${number}/comments`, "-f", `body=${body}`]);
  return `Said on #${number} why the merge queue gave it back.`;
}

if (import.meta.main) {
  const { GITHUB_REPOSITORY: repository, RUN_ID: runId } = process.env;
  if (!repository || !/^[1-9]\d*$/.test(runId ?? "") || process.argv.length > 2) {
    console.error("Usage: GITHUB_REPOSITORY=<owner>/<name> RUN_ID=<run> node scripts/merge-queue-failure-comment.mjs");
    process.exit(1);
  }
  try {
    console.log(
      await commentOnRemoval({
        api: gitHubApi,
        graphql: gitHubGraphql,
        gh: (args) => execFileSync("gh", args, { stdio: ["ignore", "ignore", "inherit"] }),
        repository,
        runId,
      }),
    );
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    process.exitCode = 1;
  }
}
