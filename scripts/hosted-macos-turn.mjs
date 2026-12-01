#!/usr/bin/env node
// A pull request's hosted macOS jobs need the job that runs this script. On a
// Linux runner it waits while push and dispatch runs (main CI, releases and
// their exact-tag CI, manual dispatches) still need hosted macOS runners.
// Those are the account's scarcest runners, and GitHub starts queued jobs
// roughly in queue order, so pull request runs that queued first held main CI
// and release jobs back for an hour or more (#836). Push and dispatch runs
// never wait here, and the wait can only delay a pull request: it ends after
// MAX_WAIT_MS, on any API error and when the repository's API budget runs low,
// and every check still runs afterwards.
import { appendFileSync } from "node:fs";
import { setTimeout as delay } from "node:timers/promises";
import { formatDuration, jobIsWaiting, latestRunJobs } from "./lib/ci-queue-wait.mjs";
import { gitHubApi } from "./lib/github-api.mjs";

// Dispatch runs are read first: an unfinished release among them holds pull
// requests without any further request.
const PRIORITY_EVENTS = Object.freeze(["workflow_dispatch", "push"]);
// Pushes to main share one concurrency group and dispatches are rare, so every
// unfinished run of either event is among its newest runs.
const RUNS_PER_EVENT = 30;
// A run queued behind its concurrency group ("pending") asks for no runner yet.
const ACTIVE_RUN_STATUSES = new Set(["requested", "queued", "waiting", "in_progress"]);
const RELEASE_WORKFLOW = ".github/workflows/release.yml";
// About the length of a healthy release, which is the longest hold.
export const MAX_WAIT_MS = 90 * 60_000;
// Holds last tens of minutes on a busy day, and each waiting job spends up to
// three requests per check, so it checks rarely.
export const RECHECK_MS = 5 * 60_000;
// Every workflow run of the repository shares GITHUB_TOKEN's hourly API budget
// (5,000 requests here). Below this many, pull requests stop waiting and leave
// the rest to push and release runs.
export const API_RESERVE = 300;

const isHostedMacos = (job) =>
  Array.isArray(job?.labels) && job.labels.some((label) => /^macos-/i.test(label));
const reachedRunner = (job) => Boolean(job?.runner_name);

// Why a pull request's hosted macOS jobs still yield to an unfinished push or
// dispatch run: the first rule whose `matches` accepts the run decides, and
// `hold` returns the reason or null. A run that stops holding is never read
// again, so a rule may stop holding only once the run needs no more hosted
// macOS runners.
export const YIELD_RULES = Object.freeze([
  Object.freeze({
    // A release asks for hosted macOS runners in stages (verification, the build
    // and the Linux supply, then Linux signing), and GitHub lists a stage's jobs
    // only once they are queued, so pull requests yield until it finishes.
    matches: (run) => run.path === RELEASE_WORKFLOW,
    hold: () => "starts its hosted macOS jobs in stages and has not finished",
  }),
  Object.freeze({
    // Every other workflow queues all its hosted macOS jobs at once (the wiring
    // test checks this), so pull requests yield until each one has a runner.
    matches: () => true,
    hold: (jobs) => {
      const macos = jobs().filter(isHostedMacos);
      if (macos.some(jobIsWaiting)) return "has hosted macOS jobs waiting for a runner";
      if (!macos.some(reachedRunner)) return "has not started its hosted macOS jobs yet";
      return null;
    },
  }),
]);

/**
 * The first unfinished push or dispatch run that a pull request's hosted
 * macOS jobs still yield to, with the reason, or null. Runs listed in
 * `settled` are skipped; each run found to no longer hold is added to it.
 */
export function nextHold({ listRuns, jobsOf, settled }) {
  for (const event of PRIORITY_EVENTS) {
    for (const run of listRuns(event)) {
      if (!ACTIVE_RUN_STATUSES.has(run?.status)) continue;
      const key = `${run.id}/${run.run_attempt ?? 1}`;
      if (settled.has(key)) continue;
      const rule = YIELD_RULES.find((candidate) => candidate.matches(run));
      const reason = rule.hold(() => jobsOf(run));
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
 * Waits until no push or dispatch run holds a pull request's hosted macOS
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
  budget: (detail) => `Stopped waiting early: ${detail}, and push and release runs need them.`,
  error: (detail) => `Stopped waiting early: ${detail}.`,
});

/** The warning for a wait that ended before its turn came, or null. */
export function turnWarning({ outcome, detail }) {
  const end = EARLY_END[outcome];
  return end ? `${end(detail)} This pull request's hosted macOS jobs start now.` : null;
}

/** The step summary in Markdown. */
export function turnSummary(result) {
  const lines = ["### Hosted macOS turn", ""];
  if (result.heldBy.length === 0 && result.outcome === "turn") {
    lines.push("No push or dispatch run needed hosted macOS runners, so this pull request's jobs started at once.");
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
  const repository = process.env.GITHUB_REPOSITORY;
  if (!repository || process.argv.length > 2) {
    console.error("Usage: GITHUB_REPOSITORY=<owner>/<name> node scripts/hosted-macos-turn.mjs");
    process.exit(1);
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
