#!/usr/bin/env node
// Says on a pull request why main's merge queue gave it back. When the public
// checks of an entry fail, GitHub takes the pull request out of the queue and
// says nothing on its page, and an author without write access can neither
// rerun the jobs nor queue it again. merge-queue-failure-comment.yml runs this
// from the default branch after every merge queue run of the public checks:
//
//   GITHUB_REPOSITORY=<owner>/<name> node scripts/merge-queue-failure-comment.mjs
//
// GitHub takes a failed entry out only once those ahead of it are done, up to 13
// minutes after its run. So each time it looks at all recent runs that failed.
// It comments only when the queue took the pull request out for this run's
// commit, once per run. A run of an entry that GitHub replaced before it failed
// says nothing about the pull request, which then stands in the queue again, and
// neither does a run that stopped because its entry was already gone. A
// change that does not compile cancels its own run (stop-early in
// public-repository.yml), so a cancelled run counts once one of its jobs failed.
import { execFileSync } from "node:child_process";
import { setTimeout as delay } from "node:timers/promises";
import { latestRunJobs } from "./lib/ci-queue-wait.mjs";
import { gitHubApi, gitHubGraphql } from "./lib/github-api.mjs";
import { lastQueueRemoval, mergeQueueEntryPullRequest, readQueueState, REPLACED_ENTRY_STEP } from "./lib/main-merge-queue.mjs";
import { RELEASE_CI_REQUIRED_JOB } from "./lib/release-gate.mjs";

// GitHub records a removal within 20 seconds after a run of the queue ends: the
// entry's own, or that of the one ahead. A maintainer's removal carries the
// entry's commit as well, and is theirs to explain.
export const LOOKS = 8;
export const LOOK_MS = 15_000;
// More runs than the queue finishes while a failed entry stands in it.
const RECENT_RUNS = 50;
const STOPPED = new Set(["failure", "cancelled"]);
const PASSED = new Set(["success", "skipped", "neutral"]);
// The step that stops a run whose entry GitHub had already replaced or removed.
const stoppedAsReplaced = (job) =>
  job.steps?.some((step) => step.name === REPLACED_ENTRY_STEP && step.conclusion === "failure") ?? false;
// The required result fails in every cancelled queue run, whatever the reason.
const failedItself = (job) =>
  !PASSED.has(job.conclusion) && job.conclusion !== "cancelled" && job.name !== RELEASE_CI_REQUIRED_JOB;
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
    ? jobs.filter((job) => failedItself(job) || (job.name === RELEASE_CI_REQUIRED_JOB && !PASSED.has(job.conclusion)))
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

/**
 * Comments on every pull request the queue gave back for one of its recent runs,
 * once per run. Resolves with a line for each run that needs no further look.
 */
export async function commentOnRemovals({ api, graphql, gh, repository, sleep = delay }) {
  // Only this workflow's own comment counts: anybody can write the marker.
  const hasComment = (run, number) => {
    for (let page = 1; ; page += 1) {
      const comments = api(`repos/${repository}/issues/${number}/comments?per_page=100&page=${page}&since=${run.created_at}`);
      if (comments.some((comment) => comment.user?.login === BOT && comment.body?.includes(marker(run.id)))) return true;
      if (comments.length < 100) return false;
    }
  };
  // One look at a run's pull request: what came of it, or null while GitHub may still record the removal.
  const look = (run) => {
    const number = mergeQueueEntryPullRequest(run.head_branch);
    const pull = readQueueState({ graphql, repository, number });
    if (pull.state !== "OPEN") return `#${number} is ${pull.state.toLowerCase()}.`;
    const entry = pull.mergeQueueEntry;
    const removal = lastQueueRemoval(pull);
    const forThisRun = removal?.beforeCommit?.oid === run.head_sha;
    // An entry that waits for its checks has no commit yet.
    if (entry && (forThisRun || (entry.headCommit && entry.headCommit.oid !== run.head_sha))) return `#${number} is in the queue again.`;
    if (!forThisRun && !(Date.parse(removal?.createdAt) > Date.parse(run.updated_at))) return null;
    if (!forThisRun || removal.reason === "manual") return `The merge queue did not take #${number} out for run ${run.id}.`;
    if (hasComment(run, number)) return `#${number} has the comment for run ${run.id}.`;
    const jobs = latestRunJobs(api, repository, run.id);
    if (jobs.some(stoppedAsReplaced)) return `Run ${run.id} stopped because GitHub had already replaced or removed its entry.`;
    if (run.conclusion === "cancelled" && !jobs.some(failedItself)) return `Run ${run.id} was cancelled before one of its jobs failed.`;
    const body = removalComment({ run, jobs, reason: removal.reason });
    gh(["api", "--method", "POST", `repos/${repository}/issues/${number}/comments`, "-f", `body=${body}`]);
    return `Said on #${number} why the merge queue gave it back.`;
  };
  const listing = api(`repos/${repository}/actions/workflows/public-repository.yml/runs?event=merge_group&status=completed&per_page=${RECENT_RUNS}`);
  let open = listing.workflow_runs.filter((run) => STOPPED.has(run.conclusion) && mergeQueueEntryPullRequest(run.head_branch));
  const outcomes = [];
  for (let looks = 1; looks <= LOOKS && open.length > 0; looks += 1) {
    if (looks > 1) await sleep(LOOK_MS);
    open = open.filter((run) => {
      try {
        const outcome = look(run);
        if (outcome) outcomes.push(outcome);
        return outcome === null;
      } catch (error) {
        // It says nothing about the other runs, and the next look may read it.
        if (looks === LOOKS) outcomes.push(`::warning::Could not look at run ${run.id}: ${error.message.split("\n")[0]}`);
        return true;
      }
    });
  }
  return outcomes;
}

if (import.meta.main) {
  const { GITHUB_REPOSITORY: repository } = process.env;
  if (!repository || process.argv.length > 2) {
    console.error("Usage: GITHUB_REPOSITORY=<owner>/<name> node scripts/merge-queue-failure-comment.mjs");
    process.exit(1);
  }
  try {
    const outcomes = await commentOnRemovals({
      api: gitHubApi,
      graphql: gitHubGraphql,
      gh: (args) => execFileSync("gh", args, { stdio: ["ignore", "ignore", "inherit"] }),
      repository,
    });
    console.log(outcomes.join("\n") || "No run of the queue failed lately.");
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    process.exitCode = 1;
  }
}
