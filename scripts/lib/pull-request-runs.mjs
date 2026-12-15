// The workflow runs of a pull request's head, and starting one again from the
// beginning: what a maintainer does by hand when a label must reach a run that
// already started (restart-urgent-checks.mjs, fork-pr.mjs). Runs read labels
// when they start, and a rerun of the failed jobs keeps the run's plan, so only
// a rerun of all jobs makes a run read a new label.
import { setTimeout as delay } from "node:timers/promises";

const POLL_MS = 5_000;
// A cancellation takes about a minute.
export const STOP_LIMIT_MS = 5 * 60_000;

/** The newest `pull_request` run of a workflow file for this head commit, or null. */
export function newestPullRequestRun({ api, repository, workflow, head }) {
  return (
    api(`repos/${repository}/actions/workflows/${workflow}/runs?event=pull_request&head_sha=${head}&per_page=1`)
      .workflow_runs[0] ?? null
  );
}

/**
 * Starts all of `run` again, after cancelling it if it is still going.
 * `stillCurrent()` says whether its pull request's head is still the run's: a
 * newer push has started runs of its own, which the old run would cancel, as
 * they share the pull request's concurrency group. Resolves with "restarted",
 * or "superseded" when it left the run alone for a newer push.
 */
export async function restartRun({ api, gh, repository, run, stillCurrent, sleep = delay }) {
  if (run.status !== "completed") {
    gh(["run", "cancel", String(run.id), "--repo", repository]);
    let stopped = false;
    for (let waited = 0; !stopped && waited < STOP_LIMIT_MS; waited += POLL_MS) {
      stopped = api(`repos/${repository}/actions/runs/${run.id}`).status === "completed";
      if (!stopped) await sleep(POLL_MS);
    }
    if (!stopped) throw new Error(`run ${run.id} did not stop in time; start it again by hand`);
  }
  if (!stillCurrent()) return "superseded";
  gh(["run", "rerun", String(run.id), "--repo", repository]);
  return "restarted";
}
