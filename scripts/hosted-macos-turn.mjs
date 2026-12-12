#!/usr/bin/env node
// Every job on a hosted macOS runner outside the release needs the two jobs that
// run this script (hosted-macos-turn.yml). Main and release work (see
// MAIN_AND_RELEASE_WORK) never waits; anything else waits while that work still
// needs hosted macOS runners. Those are the account's scarcest runners, and
// GitHub starts queued jobs roughly in queue order, so pull request runs that
// queued first held main CI and release jobs back for an hour or more (#836).
//
// `check` looks once and sends the run to `wait` unless its turn has come. A
// waiting job holds one of the 20 jobs the account may run at once, so the
// workflow lets one run per calling workflow wait on a runner and queues the
// others without one (#1379). The wait can only delay other work: it ends after
// the holding run's limit or when the checks keep failing, and the hosted macOS
// jobs then start.
import { appendFileSync } from "node:fs";
import { setTimeout as delay } from "node:timers/promises";
import { formatDuration, jobIsWaiting, latestRunJobs } from "./lib/ci-queue-wait.mjs";
import { gitHubApi } from "./lib/github-api.mjs";
import { isReleaseTag } from "./lib/public-release-contract.mjs";

// Dispatch runs are read first: an unfinished release among them holds pull
// requests without any further request.
const PRIORITY_EVENTS = Object.freeze(["workflow_dispatch", "push", "merge_group"]);
// Pushes to main share one concurrency group, main's merge queue builds only a
// few entries at once, and even a batch of branch dispatches stays well below
// this, so every unfinished main or release run is among the newest runs of its
// event.
const RUNS_PER_EVENT = 50;
// Unfinished runs. A run still queued behind its concurrency group ("pending")
// counts too: main pushes share one group, so the next main run waits there
// until the running one finishes, then creates its macOS jobs at once. Skipping
// it let a rehearsal take the runner minutes before main CI needed it
// (run 46667609468 waited from 14:27 to 15:22, #836).
const ACTIVE_RUN_STATUSES = new Set(["pending", "requested", "queued", "waiting", "in_progress"]);
const RELEASE_WORKFLOW = ".github/workflows/release.yml";
const TURN_WORKFLOW = ".github/workflows/hosted-macos-turn.yml";
// The public checks' job that calls that workflow. Their plan skips it when the
// change needs no hosted macOS job, and GitHub then lists it under this name; a
// turn that runs is listed as "<name> / <job>" instead.
export const TURN_JOB_NAME = "Hosted macOS turn";
// GitHub checks each entry of main's merge queue on its own branch under this
// prefix, and then puts exactly that commit on main.
const MERGE_QUEUE_BRANCH_PREFIX = "gh-readonly-queue/main/";
// The only main and release work: the release itself, and the public checks on
// main, on what its merge queue is about to put there (#1598), and on the
// release's exact tag. Everything else waits its turn:
// pull requests, dispatches on other branches (such as the checks the
// Dependabot jobs start), manual installer builds and measurements such as the
// release build rehearsal, also when they run on main.
const MAIN_AND_RELEASE_WORK = Object.freeze({
  [RELEASE_WORKFLOW]: (refName) => refName === "main",
  ".github/workflows/public-repository.yml": (refName) =>
    refName === "main" || refName.startsWith(MERGE_QUEUE_BRANCH_PREFIX) || isReleaseTag(refName),
});
// A release goes first until it finishes. The longest one since this turn exists
// (#1108) took 4 h 22 min, and GitHub ends a job on a hosted runner after six hours.
export const RELEASE_WAIT_LIMIT_MS = 5 * 60 * 60_000;
// Frequent merges can keep a main run queued all day, so other work yields to
// main runs for a shorter time.
export const MAIN_WAIT_LIMIT_MS = 90 * 60_000;
export const RECHECK_MS = 5 * 60_000;
// One failed check says nothing about the runs ahead, so the wait goes on until
// this many in a row fail.
export const MAX_FAILED_CHECKS = 3;
// Every workflow run of the repository shares GITHUB_TOKEN's hourly API budget
// (5,000 requests here). Below this many, a check reads nothing and leaves the
// rest to push and release runs.
export const API_RESERVE = 300;

/**
 * Whether a push, merge queue or dispatch run of `workflow` (its path in the
 * repository) on `refName` is main or release work. Pull request runs never are.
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
const turnSkipped = (job) => job?.name === TURN_JOB_NAME && job.conclusion === "skipped";

// Why other work still yields its hosted macOS jobs to an unfinished
// main or release run: the first rule whose `matches` accepts the run decides,
// `hold` returns the reason or null, and no run waits for it once it has waited
// `limitMs`. A run that stops holding is never read again, so a rule may stop
// holding only once the run needs no more hosted macOS runners.
export const YIELD_RULES = Object.freeze([
  Object.freeze({
    // A release asks for hosted macOS runners in stages (verification, the build
    // and the Linux supply, then Linux signing), and GitHub lists a stage's jobs
    // only once they are queued, so other work yields until it finishes.
    matches: (run) => run.path === RELEASE_WORKFLOW,
    limitMs: RELEASE_WAIT_LIMIT_MS,
    hold: () => "starts its hosted macOS jobs in stages and has not finished",
  }),
  Object.freeze({
    // Every other workflow queues all its hosted macOS jobs at once (the wiring
    // test checks this), so other work yields until each has a runner, or until
    // the run skips its turn because it has none.
    matches: () => true,
    limitMs: MAIN_WAIT_LIMIT_MS,
    hold: (jobs, run) => {
      if (run.status === "pending") return "waits for the main run ahead of it, then needs hosted macOS runners";
      const listed = jobs();
      if (listed.some(turnSkipped)) return null;
      const macos = listed.filter(isHostedMacos);
      if (macos.some(jobIsWaiting)) return "has hosted macOS jobs waiting for a runner";
      if (!macos.some(reachedRunner)) return "has not started its hosted macOS jobs yet";
      return null;
    },
  }),
]);

/**
 * The first unfinished main or release run that other work still
 * yields its hosted macOS jobs to, with the reason and the limit of the wait, or
 * null. Runs listed in `settled` are skipped; each run found to no longer hold
 * is added to it.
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
      if (reason) return { run, reason, limitMs: rule.limitMs };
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

/** The current hold or null; throws when it cannot tell. */
function readHold({ api, repository, settled = new Set() }) {
  const remaining = api("rate_limit")?.resources?.core?.remaining;
  if (!Number.isFinite(remaining)) throw new Error("the API budget is unreadable");
  if (remaining < API_RESERVE) throw new Error(`only ${remaining} API requests remain this hour`);
  return nextHold({
    listRuns: listRunsOf(api, repository),
    jobsOf: (run) => latestRunJobs(api, repository, run.id),
    settled,
  });
}

const messageOf = (error) => (error instanceof Error ? error.message : String(error));
const describeHold = ({ run, reason }) => `${run.name} run ${run.id} (${run.event} on ${run.head_branch}) ${reason}`;

/** Why a run that just asked for its turn has to wait, or null when its jobs may start. */
export function reasonToWait({ api, repository }) {
  try {
    const hold = readHold({ api, repository });
    return hold && describeHold(hold);
  } catch (error) {
    return `the check failed: ${messageOf(error)}`;
  }
}

/**
 * Waits until no main or release run holds other work's hosted macOS jobs.
 * `since` is when the run asked for its turn, so the time it was queued behind
 * other waiting runs counts. Resolves with the outcome (turn, timeout or error),
 * the time waited and the last reason each holding run gave; it never rejects.
 */
export async function waitForHostedMacosTurn({
  api,
  repository,
  since,
  now = Date.now,
  sleep = delay,
  log = console.log,
}) {
  const settled = new Set();
  const heldBy = new Map();
  const result = (outcome, detail = null) => ({
    outcome,
    detail,
    waitedMs: now() - since,
    heldBy: [...heldBy.values()],
  });
  let failedChecks = 0;
  for (;;) {
    let why;
    let pause = RECHECK_MS;
    try {
      const hold = readHold({ api, repository, settled });
      if (hold === null) return result("turn");
      failedChecks = 0;
      heldBy.set(hold.run.id, hold);
      const left = hold.limitMs - (now() - since);
      if (left <= 0) return result("timeout");
      why = describeHold(hold);
      pause = Math.min(pause, left);
    } catch (error) {
      failedChecks += 1;
      if (failedChecks === MAX_FAILED_CHECKS) return result("error", messageOf(error));
      why = `The check failed: ${messageOf(error)}`;
    }
    log(`${why}; checking again in ${formatDuration(pause)}.`);
    await sleep(pause);
  }
}

const EARLY_END = Object.freeze({
  timeout: ({ waitedMs }) => `Stopped waiting after ${formatDuration(waitedMs)}.`,
  error: ({ detail }) => `Stopped waiting early: ${detail}.`,
});

/** The warning for a wait that ended before its turn came, or null. */
export function turnWarning(result) {
  const end = EARLY_END[result.outcome];
  return end ? `${end(result)} This run's hosted macOS jobs start now.` : null;
}

/** The step summary in Markdown. */
export function turnSummary(result) {
  const waited = formatDuration(result.waitedMs);
  const lines = ["### Hosted macOS turn", ""];
  if (result.heldBy.length === 0) {
    lines.push(
      result.outcome === "turn"
        ? `No main or release run was ahead any more when this job checked, ${waited} after the run asked for its turn.`
        : `Waited ${waited}, and every check for main and release runs failed.`,
      "",
    );
  } else {
    lines.push(`Waited ${waited} while these runs went first:`, "");
    for (const { run, reason } of result.heldBy) {
      lines.push(`- ${run.name} run [${run.id}](${run.html_url}) (${run.event} on \`${run.head_branch}\`) ${reason}`);
    }
    lines.push("");
  }
  const warning = turnWarning(result);
  if (warning) lines.push(warning);
  return `${lines.join("\n").trimEnd()}\n`;
}

const MODES = Object.freeze({
  check({ repository, event, refName }) {
    // In a called workflow this names the calling workflow. Without it the turn
    // cannot tell main and release work apart, so it lets the jobs start.
    const workflow = workflowPath(process.env.GITHUB_WORKFLOW_REF);
    if (!workflow || workflow === TURN_WORKFLOW) {
      console.log(`::warning::The calling workflow is unknown (${process.env.GITHUB_WORKFLOW_REF ?? "unset"}), so the hosted macOS jobs start now.`);
      return;
    }
    if (isMainOrReleaseWork({ event, workflow, refName })) {
      console.log(`This ${event} run of ${workflow} on ${refName} is main or release work, so its hosted macOS jobs never wait.`);
      return;
    }
    const reason = reasonToWait({ api: gitHubApi, repository });
    if (reason === null) {
      console.log("No main or release run needs hosted macOS runners, so this run's hosted macOS jobs start now.");
      return;
    }
    console.log(`This run waits its turn: ${reason}`);
    appendFileSync(process.env.GITHUB_OUTPUT, `waiting-since=${Date.now()}\n`);
  },

  async wait({ repository }) {
    const since = Number(process.env.WAITING_SINCE || Number.NaN);
    if (!Number.isFinite(since)) throw new Error("WAITING_SINCE must be the time the check job reported");
    const result = await waitForHostedMacosTurn({ api: gitHubApi, repository, since });
    const summary = turnSummary(result);
    console.log(summary);
    const warning = turnWarning(result);
    if (warning) console.log(`::warning::${warning}`);
    if (process.env.GITHUB_STEP_SUMMARY) appendFileSync(process.env.GITHUB_STEP_SUMMARY, summary);
  },
});

if (import.meta.main) {
  const { GITHUB_REPOSITORY: repository, GITHUB_EVENT_NAME: event, GITHUB_REF_NAME: refName } = process.env;
  const [mode, ...rest] = process.argv.slice(2);
  if (!repository || !event || !refName || !Object.hasOwn(MODES, mode ?? "") || rest.length > 0) {
    console.error("Usage: GITHUB_REPOSITORY=… GITHUB_EVENT_NAME=… GITHUB_REF_NAME=… node scripts/hosted-macos-turn.mjs check|wait");
    process.exit(1);
  }
  await MODES[mode]({ repository, event, refName });
}
