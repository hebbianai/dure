#!/usr/bin/env node
// A pull request run gives way to main and release work while the account's
// hosted machines are full (#2866). GitHub hands a free machine to the job that
// has waited longest, so pull request jobs that came first stand in front of the
// merge queue's and the release's, and on 2026-12-21 the queue's first job waited
// 21 minutes behind 70 of them.
//
// The plan job of public-repository.yml runs this first on a pull request. Pull
// request runs plan in a few lanes, one at a time in each: the others wait for
// their turn in the job's concurrency group, without a machine. So while the run
// at the front of a lane gives way, the runs behind it add no job to GitHub's
// line, and only one machine per lane waits. linux-desktop.yml runs it too, in a
// job of its own without a lane, before a pull request's packages build.
//
// It gives way while a job of main or release work (hosted-macos-turn.mjs says
// which runs are) has waited a minute or more for a hosted machine other than a
// Mac, until GIVE_WAY_LIMIT_MS after the run started. The Macs have a line of
// their own. It never fails a run, and it goes on at once when GitHub can't be
// read. The repository variable that switches it off acts in the workflow
// (docs/maintainers/ci-switches.md).
import { appendFileSync } from "node:fs";
import { formatDuration } from "./lib/ci-queue-wait.mjs";
import { gitHubApi } from "./lib/github-api.mjs";
import {
  isMainOrReleaseWork,
  PRIORITY_EVENTS,
  reader,
  RUNS_PER_EVENT,
  STARTED_RUN_STATUSES,
  waitForTurn,
} from "./hosted-macos-turn.mjs";

export const GIVE_WAY_LIMIT_MS = 15 * 60_000;
// A job waits a few seconds for a machine even on a calm day.
export const WAITED_ENOUGH_MS = 60_000;
// This step only orders runs, so it leaves GITHUB_TOKEN's hourly budget (5,000
// here) to the merge queue and the release well before they would run short.
export const API_RESERVE = 1_500;

const messageOf = (error) => (error instanceof Error ? error.message : String(error));
const sharedHosted = (labels) =>
  Array.isArray(labels) && labels.length > 0 && !labels.some((label) => /^macos-|^self-hosted$/i.test(label));

/**
 * Of `jobs`, the one that has waited longest for a hosted machine other than a
 * Mac, as `{ job, since }`, when that is at least WAITED_ENOUGH_MS; else null.
 */
export function waitingJob(jobs, now) {
  let found = null;
  for (const job of jobs) {
    if (job?.status !== "queued" || !sharedHosted(job.labels)) continue;
    const since = Date.parse(job.created_at ?? "");
    if (!Number.isFinite(since) || now - since < WAITED_ENOUGH_MS) continue;
    if (!found || since < found.since) found = { job, since };
  }
  return found;
}

/**
 * The first unfinished run of main or release work found with such a job, as
 * `{ waiting: { run, job, since } }`, or `{ waiting: null }`. It reads a run's
 * jobs only until it finds one, queued runs first. Throws when GitHub can't be
 * read.
 */
export function readPriorityWait({ api, repository, now }) {
  const { listRuns, withJobs } = reader({ api, repository, reserve: API_RESERVE });
  const runs = PRIORITY_EVENTS.flatMap((event) => listRuns(`event=${event}&per_page=${RUNS_PER_EVENT}`))
    .filter(
      (run) =>
        STARTED_RUN_STATUSES.has(run.status) &&
        isMainOrReleaseWork({ event: run.event, workflow: run.path, refName: run.head_branch }),
    )
    // GitHub calls a run "queued" while one of its jobs waits for a runner.
    .sort((left, right) => Number(right.status === "queued") - Number(left.status === "queued"));
  for (const run of runs) {
    const found = waitingJob(withJobs(run).jobs, now);
    if (found) return { waiting: { run, ...found } };
  }
  return { waiting: null };
}

const pastLimit = ({ now, askedAt }) => now - askedAt >= GIVE_WAY_LIMIT_MS;

/** Whether the run goes on now, and why, from what readPriorityWait found. */
export function decideGiveWay(state) {
  if (pastLimit(state)) return { start: true, because: "limit" };
  if (state.problem) return { start: true, because: "unread" };
  if (!state.waiting) return { start: true, because: "room" };
  const { run, job, since } = state.waiting;
  return {
    start: false,
    run,
    reason: `has the job "${job.name}" waiting ${formatDuration(state.now - since)} for a hosted machine`,
  };
}

/** When this run started, for the limit: its latest attempt's start. */
export function runStartedAt({ api, repository, runId }) {
  const run = api(`repos/${repository}/actions/runs/${runId}`);
  const started = Date.parse(run?.run_started_at ?? run?.created_at ?? "");
  if (!Number.isFinite(started)) throw new Error(`run ${runId} has no start time`);
  return started;
}

/** Gives way until decideGiveWay lets the run go on; resolves with why, never rejects. */
export async function giveWay({ api, repository, runId, now = Date.now, sleep, log = console.log }) {
  let askedAt = now();
  try {
    askedAt = runStartedAt({ api, repository, runId });
  } catch (error) {
    log(`The run's start is unreadable, so the limit counts from now: ${messageOf(error)}`);
  }
  return waitForTurn({
    readSwitch: () => false,
    // A run that waited out the limit in its lane reads nothing more.
    read: () => (pastLimit({ now: now(), askedAt }) ? {} : readPriorityWait({ api, repository, now: now() })),
    decide: decideGiveWay,
    askedAt,
    now,
    ...(sleep ? { sleep } : {}),
    log,
  });
}

const OUTCOMES = Object.freeze({
  room: "No merge queue, main or release job waits for a hosted machine, so the checks start now.",
  limit: "15 minutes have passed since the run started, so the checks start now.",
  unread: "GitHub could not be read, so the checks start now.",
});

/** Whether a limit, not room, ended a wait that held the run back. */
export const gaveUp = (result) => result.because === "limit" && result.heldBy.length > 0;

/** The step summary in Markdown. */
export function giveWaySummary(result) {
  const lines = ["### Giving way to merges and releases", ""];
  if (result.heldBy.length > 0) {
    lines.push("This run gave way to:", "");
    for (const { run, reason } of result.heldBy) {
      lines.push(`- ${run.name} run [${run.id}](${run.html_url}) (${run.event} on \`${run.head_branch}\`) ${reason}`);
    }
    lines.push("");
  }
  lines.push(`${OUTCOMES[result.because] ?? `The checks start now (${result.because}).`} That is ${formatDuration(result.waitedMs)} after the run started.`);
  return `${lines.join("\n")}\n`;
}

if (import.meta.main) {
  const { GITHUB_REPOSITORY: repository, GITHUB_RUN_ID: runId } = process.env;
  if (!repository || !runId || process.argv.length > 2) {
    console.error("Usage: GITHUB_REPOSITORY=… GITHUB_RUN_ID=… node scripts/pull-request-turn.mjs");
    process.exit(1);
  }
  const result = await giveWay({ api: gitHubApi, repository, runId });
  const summary = giveWaySummary(result);
  console.log(summary);
  if (gaveUp(result)) console.log("::warning::Stopped giving way to merges and releases after 15 minutes. The checks start now.");
  if (process.env.GITHUB_STEP_SUMMARY) appendFileSync(process.env.GITHUB_STEP_SUMMARY, summary);
}
