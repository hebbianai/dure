#!/usr/bin/env node
// Cancels the checks of merge queue entries that GitHub has replaced (#1598).
//
// When an entry fails or main moves outside the queue, GitHub rebuilds the
// entries behind it on new commits and starts new runs, but leaves the old runs
// going. Nothing waits for their result, and they keep hosted macOS runners, of
// which the account has five, and their place in front of the new runs.
//
// GitHub keeps a branch for every entry it is checking and deletes it once the
// entry is replaced, removed or merged, so an unfinished run whose branch is
// gone was replaced. Cancelling a run that is still needed would throw its pull
// request out of the queue, so in doubt this cancels nothing: the next entry's
// cleanup looks again. That is also when the run of an entry goes that left the
// queue with none behind it, because only a new entry starts a cleanup.
import { execFileSync } from "node:child_process";
import { appendFileSync } from "node:fs";
import { gitHubApi } from "./lib/github-api.mjs";
import { MERGE_QUEUE_BRANCH_PREFIX, mergeQueueEntryBase } from "./lib/main-merge-queue.mjs";

// The checks the queue waits for. Not this workflow's own runs, which are also
// on the entries' branches.
const WORKFLOW = "public-repository.yml";

const messageOf = (error) => (error instanceof Error ? error.message : String(error));

/**
 * Cancels, through `api(route)` and `cancel(runId)`, the runs of replaced
 * entries. `entry` is the commit of the entry this cleanup runs for. Returns the
 * step summary and how many runs could not be cancelled; one failure does not
 * stop the others.
 */
export function cancelReplacedRuns({ api, cancel, repository, entry }) {
  const lines = ["### Merge queue cleanup", ""];
  const done = (failures = 0) => ({ summary: `${lines.join("\n")}\n`, failures });

  // The runs first: an entry's branch exists before its run, so a run listed
  // here whose branch is missing afterwards is not a new one.
  const runs = api(`repos/${repository}/actions/workflows/${WORKFLOW}/runs?event=merge_group&per_page=100`)?.workflow_runs;
  if (!Array.isArray(runs)) throw new Error("the merge queue run listing is incomplete");
  const branches = api(`repos/${repository}/git/matching-refs/heads/${MERGE_QUEUE_BRANCH_PREFIX}?per_page=100`);
  if (!Array.isArray(branches)) throw new Error("the merge queue branch listing is incomplete");
  const current = new Set(branches.map((branch) => branch.object.sha));

  // This entry's branch existed when GitHub started this run. Without it the
  // entry was replaced itself, or the listing does not show the queue as it is.
  if (!current.has(entry)) {
    lines.push("This entry is no longer in the queue, so its cleanup is left to the entries that are.");
    return done();
  }
  const replaced = runs.filter(
    (run) => run.status !== "completed" && mergeQueueEntryBase(run.head_branch) && !current.has(run.head_sha),
  );
  let failures = 0;
  for (const run of replaced) {
    const name = `[run ${run.id}](${run.html_url}) of \`${run.head_branch}\``;
    try {
      // An entry that landed has no branch either, and its run is evidence for
      // main. It normally completes before the merge; main moves before the
      // branch is deleted, so this comparison shows any that has not.
      const { status } = api(`repos/${repository}/compare/${run.head_sha}...main`);
      if (status === "ahead" || status === "identical") {
        lines.push(`- Kept the ${name}: its commit is on main.`);
        continue;
      }
      cancel(run.id);
      lines.push(`- Cancelled the ${name}: its entry was replaced or removed.`);
    } catch (error) {
      if (hasFinished(api, repository, run.id)) {
        lines.push(`- The ${name} finished before it could be cancelled.`);
        continue;
      }
      failures += 1;
      lines.push(`- Could not cancel the ${name}: ${messageOf(error)}`);
    }
  }
  if (replaced.length === 0) lines.push("No replaced run is unfinished.");
  return done(failures);
}

function hasFinished(api, repository, runId) {
  try {
    return api(`repos/${repository}/actions/runs/${runId}`).status === "completed";
  } catch {
    return false;
  }
}

if (import.meta.main) {
  try {
    const { GITHUB_REPOSITORY: repository, GITHUB_SHA: entry } = process.env;
    if (!repository || !entry || process.argv.length > 2) {
      throw new Error("Usage: GITHUB_REPOSITORY=<owner>/<name> GITHUB_SHA=<entry commit> node scripts/merge-queue-cleanup.mjs");
    }
    const { summary, failures } = cancelReplacedRuns({
      api: gitHubApi,
      cancel: (runId) =>
        execFileSync("gh", ["run", "cancel", String(runId), "--repo", repository], { stdio: ["ignore", "ignore", "pipe"] }),
      repository,
      entry,
    });
    console.log(summary);
    if (process.env.GITHUB_STEP_SUMMARY) appendFileSync(process.env.GITHUB_STEP_SUMMARY, summary);
    if (failures > 0) process.exitCode = 1;
  } catch (error) {
    console.error(messageOf(error));
    process.exitCode = 1;
  }
}
