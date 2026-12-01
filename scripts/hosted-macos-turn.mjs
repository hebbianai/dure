#!/usr/bin/env node
// Every job on a hosted macOS runner outside the release needs the job that
// runs this script. Unless its run is main or release work (see
// MAIN_AND_RELEASE_WORK), it waits, on a Linux runner, while main and release
// work still needs hosted macOS runners. Those are the account's scarcest runners,
// and GitHub starts queued jobs roughly in queue order, so pull request runs
// that queued first held main CI and release jobs back for an hour or more
// (#836). Main and release work never waits here, and the wait can only delay
// other work: it ends after MAX_WAIT_MS, on any API error and when the
// repository's API budget runs low, and every check still runs afterwards.
import { appendFileSync } from "node:fs";
import { setTimeout as delay } from "node:timers/promises";
import { formatDuration, jobIsWaiting, latestRunJobs } from "./lib/ci-queue-wait.mjs";
import { gitHubApi } from "./lib/github-api.mjs";
import { isReleaseTag } from "./lib/public-release-contract.mjs";

// Dispatch runs are read first: an unfinished release among them holds pull
// requests without any further request.
const PRIORITY_EVENTS = Object.freeze(["workflow_dispatch", "push"]);
// Pushes to main share one concurrency group, and even a batch of branch
// dispatches stays well below this, so every unfinished main or release run is
// among the newest runs of its event.
const RUNS_PER_EVENT = 50;
// Unfinished runs. A run still queued behind its concurrency group ("pending")
// counts too: main pushes share one group, so the next main run waits there
// until the running one finishes, then creates its macOS jobs at once. Skipping
// it let a rehearsal take the runner minutes before main CI needed it
// (run 46667609468 waited from 14:27 to 15:22, #836).
const ACTIVE_RUN_STATUSES = new Set(["pending", "requested", "queued", "waiting", "in_progress"]);
const RELEASE_WORKFLOW = ".github/workflows/release.yml";
const TURN_WORKFLOW = ".github/workflows/hosted-macos-turn.yml";
// The only main and release work: the release itself, and the public checks
// it requires on main and on its exact tag. Everything else waits its turn:
// pull requests, dispatches on other branches (such as the checks the
// Dependabot jobs start), manual installer builds and measurements such as the
// release build rehearsal, also when they run on main.
const MAIN_AND_RELEASE_WORK = Object.freeze({
  [RELEASE_WORKFLOW]: (refName) => refName === "main",
  ".github/workflows/public-repository.yml": (refName) => refName === "main" || isReleaseTag(refName),
});
// About the length of a healthy release, which is the longest hold.
export const MAX_WAIT_MS = 90 * 60_000;
// Holds last tens of minutes on a busy day, and each waiting job spends up to
// three requests per check, so it checks rarely.
export const RECHECK_MS = 5 * 60_000;
// Every workflow run of the repository shares GITHUB_TOKEN's hourly API budget
// (5,000 requests here). Below this many, waiting runs stop waiting and leave
// the rest to push and release runs.
export const API_RESERVE = 300;

/**
 * Whether a push or dispatch run of `workflow` (its path in the repository) on
 * `refName` is main or release work. Pull request runs never are.
 */
export function isMainOrReleaseWork({ event, workflow, refName }) {
  if (!PRIORITY_EVENTS.includes(event)) return false;
  return MAIN_AND_RELEASE_WORK[workflow]?.(refName) ?? false;
}

/** The workflow's path in its repository, from GITHUB_WORKFLOW_REF (owner/name/path@ref). */
export function workflowPath(workflowRef) {
  return workflowRef?.match(/^[^/]+\/[^/]+\/(.+?)@/)?.[1] ?? null;
}

const isHostedMacos = (job) =>
  Array.isArray(job?.labels) && job.labels.some((label) => /^macos-/i.test(label));
const reachedRunner = (job) => Boolean(job?.runner_name);

// Why other work still yields its hosted macOS jobs to an unfinished
// main or release run: the first rule whose `matches` accepts the run decides, and
// `hold` returns the reason or null. A run that stops holding is never read
// again, so a rule may stop holding only once the run needs no more hosted
// macOS runners.
export const YIELD_RULES = Object.freeze([
  Object.freeze({
    // A release asks for hosted macOS runners in stages (verification, the build
    // and the Linux supply, then Linux signing), and GitHub lists a stage's jobs
    // only once they are queued, so other work yields until it finishes.
    matches: (run) => run.path === RELEASE_WORKFLOW,
    hold: () => "starts its hosted macOS jobs in stages and has not finished",
  }),
  Object.freeze({
    // Every other workflow queues all its hosted macOS jobs at once (the wiring
    // test checks this), so other work yields until each has a runner.
    matches: () => true,
    hold: (jobs, run) => {
      if (run.status === "pending") return "waits for the main run ahead of it, then needs hosted macOS runners";
      const macos = jobs().filter(isHostedMacos);
      if (macos.some(jobIsWaiting)) return "has hosted macOS jobs waiting for a runner";
      if (!macos.some(reachedRunner)) return "has not started its hosted macOS jobs yet";
      return null;
    },
  }),
]);

/**
 * The first unfinished main or release run that other work still
 * yields its hosted macOS jobs to, with the reason, or null. Runs listed in
 * `settled` are skipped; each run found to no longer hold is added to it.
 */
export function nextHold({ listRuns, jobsOf, settled }) {
  for (const event of PRIORITY_EVENTS) {
    for (const run of listRuns(event)) {
      if (!ACTIVE_RUN_STATUSES.has(run?.status)) continue;
      if (!isMainOrReleaseWork({ event: run.event, workflow: run.path, refName: run.head_branch })) continue;
      const key = `${run.id}/${run.run_attempt ?? 1}`;
      if (settled.has(key)) continue;
      const rule = YIELD_RULES.find((candidate) => candidate.matches(run));
      const reason = rule.hold(() => jobsOf(run), run);
      if (reason) return { run, reason };
      settled.add(key);
    }
  }
  return null;
}

function listRunsOf(api, repository) {
  return (event) => {
    const runs = api(
      `repos/${repository}/actions/runs?event=${event}&per_page=${RUNS_PER_EVENT}&exclude_pull_requests=true`,
    )?.workflow_runs;
    if (!Array.isArray(runs)) throw new Error(`the ${event} run listing is incomplete`);
    return runs;
  };
}

const describeRun = (run) => `${run.name} run ${run.id} (${run.event} on ${run.head_branch})`;

/**
 * Waits until no main or release run holds other work's hosted macOS
 * jobs. Resolves with the outcome (turn, timeout, budget or error), the time
 * waited and the last reason each holding run gave; it never rejects.
 */
export async function waitForHostedMacosTurn({
  api,
  repository,
  now = Date.now,
  sleep = delay,
  log = console.log,
}) {
  const started = now();
  const settled = new Set();
  const heldBy = new Map();
  const result = (outcome, detail = null) => ({
    outcome,
    detail,
    waitedMs: now() - started,
    heldBy: [...heldBy.values()],
  });
  for (;;) {
    let hold;
    let remaining;
    try {
      remaining = api("rate_limit")?.resources?.core?.remaining;
      if (!Number.isFinite(remaining)) throw new Error("the API budget is unreadable");
      if (remaining < API_RESERVE) return result("budget", `${remaining} API requests remain this hour`);
      hold = nextHold({
        listRuns: listRunsOf(api, repository),
        jobsOf: (run) => latestRunJobs(api, repository, run.id),
        settled,
      });
    } catch (error) {
      return result("error", error instanceof Error ? error.message : String(error));
    }
    if (hold === null) return result("turn");
    heldBy.set(hold.run.id, hold);
    const left = MAX_WAIT_MS - (now() - started);
    if (left <= 0) return result("timeout");
    const pause = Math.min(RECHECK_MS, left);
    log(
      `Waiting for ${describeRun(hold.run)}, which ${hold.reason}; checking again in ` +
        `${formatDuration(pause)} (${remaining} API requests left this hour).`,
    );
    await sleep(pause);
  }
}

const EARLY_END = Object.freeze({
  timeout: () => `Stopped waiting after ${formatDuration(MAX_WAIT_MS)}.`,
  budget: (detail) => `Stopped waiting early: ${detail}, and main and release runs need them.`,
  error: (detail) => `Stopped waiting early: ${detail}.`,
});

/** The warning for a wait that ended before its turn came, or null. */
export function turnWarning({ outcome, detail }) {
  const end = EARLY_END[outcome];
  return end ? `${end(detail)} This run's hosted macOS jobs start now.` : null;
}

/** The step summary in Markdown. */
export function turnSummary(result) {
  const lines = ["### Hosted macOS turn", ""];
  if (result.heldBy.length === 0 && result.outcome === "turn") {
    lines.push("No main or release run needed hosted macOS runners, so this run's hosted macOS jobs started at once.");
  } else if (result.heldBy.length > 0) {
    lines.push(`Waited ${formatDuration(result.waitedMs)} while these runs went first:`, "");
    for (const { run, reason } of result.heldBy) {
      lines.push(`- ${run.name} run [${run.id}](${run.html_url}) (${run.event} on \`${run.head_branch}\`), which ${reason}`);
    }
    lines.push("");
  }
  const warning = turnWarning(result);
  if (warning) lines.push(warning);
  return `${lines.join("\n").trimEnd()}\n`;
}

if (import.meta.main) {
  const { GITHUB_REPOSITORY: repository, GITHUB_EVENT_NAME: event, GITHUB_REF_NAME: refName } = process.env;
  if (!repository || !event || !refName || process.argv.length > 2) {
    console.error("Usage: GITHUB_REPOSITORY=… GITHUB_EVENT_NAME=… GITHUB_REF_NAME=… node scripts/hosted-macos-turn.mjs");
    process.exit(1);
  }
  // In a called workflow this names the calling workflow. Without it the turn
  // cannot tell main and release work apart, and like any failure it lets the
  // jobs start.
  const workflow = workflowPath(process.env.GITHUB_WORKFLOW_REF);
  if (!workflow || workflow === TURN_WORKFLOW) {
    console.log(`::warning::The calling workflow is unknown (${process.env.GITHUB_WORKFLOW_REF ?? "unset"}), so the hosted macOS jobs start now.`);
    process.exit(0);
  }
  if (isMainOrReleaseWork({ event, workflow, refName })) {
    console.log(`This ${event} run of ${workflow} on ${refName} is main or release work, so its hosted macOS jobs never wait.`);
    process.exit(0);
  }
  // Nothing here fails the job: a wait that cannot finish lets the jobs start.
  try {
    const result = await waitForHostedMacosTurn({ api: gitHubApi, repository });
    const summary = turnSummary(result);
    console.log(summary);
    const warning = turnWarning(result);
    if (warning) console.log(`::warning::${warning}`);
    if (process.env.GITHUB_STEP_SUMMARY) appendFileSync(process.env.GITHUB_STEP_SUMMARY, summary);
  } catch (error) {
    console.log(`::warning::${error instanceof Error ? error.message : String(error)}`);
  }
}
