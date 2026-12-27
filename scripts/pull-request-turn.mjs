#!/usr/bin/env node
// A pull request run, and a dispatched run of the public checks on a branch,
// starts its checks only while the account's hosted machines have room (#2866,
// #4544). GitHub hands a free machine to the job that has waited longest, so
// jobs that came first stand in front of the merge queue's, main's and the
// release's. Looking only for a waiting job of that work was too late: on
// 2026-12-27 up to 52 pull request jobs already stood in GitHub's line when
// main's came, and each stage of main's checks waited 5 to 10 minutes.
//
// So these runs wait here instead of in GitHub's line. The plan job of
// public-repository.yml runs this first, one run at a time: the others wait for
// their turn in the job's concurrency group, without a machine. Only
// the jobs of the last run or two then stand in front of the work that goes
// first, which never waits here. linux-desktop.yml runs it too, in a job of its own outside that
// group, before a pull request's packages build.
//
// It gives way while any job has waited a minute or more for a hosted machine
// other than a Mac, for at most GIVE_WAY_LIMIT_MS. The Macs have a line of their
// own (hosted-macos-turn.mjs). It never fails a run, and it goes on at once when
// GitHub can't be read. The repository variable that switches it off acts in the
// workflow (docs/maintainers/ci-switches.md).
import { appendFileSync } from "node:fs";
import { formatDuration } from "./lib/ci-queue-wait.mjs";
import { gitHubApi } from "./lib/github-api.mjs";
import { reader, waitForTurn } from "./hosted-macos-turn.mjs";

// Counted from when the run came to the front.
export const GIVE_WAY_LIMIT_MS = 15 * 60_000;
// A job waits a few seconds for a machine even on a calm day.
export const WAITED_ENOUGH_MS = 60_000;
// GitHub has left a job without a machine for hours while others got theirs. Such
// a job says nothing about room, and must not hold everyone in the line.
export const STUCK_MS = 60 * 60_000;
// The runs behind the front wait for it, so it looks again soon.
export const LOOK_AGAIN_MS = 60_000;
// This step only orders runs, so it leaves GITHUB_TOKEN's hourly budget (5,000
// here) to the merge queue and the release well before they would run short.
export const API_RESERVE = 1_500;

const sharedHosted = (labels) =>
  Array.isArray(labels) && labels.some((label) => /^(?:ubuntu|windows)-/i.test(label));

/**
 * Of `jobs`, the one that has waited longest for a hosted machine other than a
 * Mac, as `{ job, since }`, when that is at least WAITED_ENOUGH_MS; else null. A
 * job that has waited longer than STUCK_MS doesn't count.
 */
export function waitingJob(jobs, now) {
  let found = null;
  for (const job of jobs) {
    if (job?.status !== "queued" || !sharedHosted(job.labels)) continue;
    const since = Date.parse(job.created_at ?? "");
    if (!Number.isFinite(since) || now - since < WAITED_ENOUGH_MS || now - since > STUCK_MS) continue;
    if (!found || since < found.since) found = { job, since };
  }
  return found;
}

/**
 * The first run found with such a job, as `{ waiting: { run, job, since } }`, or
 * `{ waiting: null }`. GitHub calls a run "queued" while one of its jobs waits
 * for a runner, and "pending" while it waits behind a concurrency group, so the
 * runs behind this one don't count. It reads the oldest runs first, and a run's
 * jobs only until it finds one. Throws when GitHub can't be read.
 */
export function readLongWait({ api, repository, now }) {
  const { listRuns, withJobs } = reader({ api, repository, reserve: API_RESERVE });
  for (const run of listRuns("status=queued&per_page=100").reverse()) {
    const found = waitingJob(withJobs(run).jobs, now);
    if (found) return { waiting: { run, ...found } };
  }
  return { waiting: null };
}

/** Whether the run goes on now, and why, from what readLongWait found. */
export function decideGiveWay(state) {
  if (state.now - state.frontSince >= GIVE_WAY_LIMIT_MS) return { start: true, because: "limit" };
  if (state.problem) return { start: true, because: "unread" };
  if (!state.waiting) return { start: true, because: "room" };
  const { run, job, since } = state.waiting;
  return {
    start: false,
    run,
    reason: `has the job "${job.name}" waiting ${formatDuration(state.now - since)} for a hosted machine`,
  };
}

/** Gives way until decideGiveWay lets the run go on; resolves with why, never rejects. */
export function giveWay({ api, repository, now = Date.now, sleep, log = console.log }) {
  return waitForTurn({
    readSwitch: () => false,
    read: () => readLongWait({ api, repository, now: now() }),
    decide: decideGiveWay,
    askedAt: now(),
    recheckMs: LOOK_AGAIN_MS,
    now,
    ...(sleep ? { sleep } : {}),
    log,
  });
}

const OUTCOMES = Object.freeze({
  room: "No job waits long for a hosted machine, so the checks start now.",
  limit: "This run gave way for 15 minutes, the longest time allowed, so the checks start now.",
  unread: "GitHub could not be read, so the checks start now.",
});

/** The step summary in Markdown. */
export function giveWaySummary(result) {
  const lines = ["### Waiting for room on the hosted machines", ""];
  if (result.heldBy.length > 0) {
    lines.push("This run gave way to:", "");
    for (const { run, reason } of result.heldBy) {
      lines.push(`- ${run.name} run [${run.id}](${run.html_url}) (${run.event} on \`${run.head_branch}\`) ${reason}`);
    }
    lines.push("");
  }
  lines.push(`${OUTCOMES[result.because] ?? `The checks start now (${result.because}).`} That is ${formatDuration(result.waitedMs)} after its turn came to look.`);
  return `${lines.join("\n")}\n`;
}

if (import.meta.main) {
  const { GITHUB_REPOSITORY: repository } = process.env;
  if (!repository || process.argv.length > 2) {
    console.error("Usage: GITHUB_REPOSITORY=… node scripts/pull-request-turn.mjs");
    process.exit(1);
  }
  const result = await giveWay({ api: gitHubApi, repository });
  const summary = giveWaySummary(result);
  console.log(summary);
  if (result.because === "limit") console.log("::warning::Stopped giving way after 15 minutes. The checks start now.");
  if (process.env.GITHUB_STEP_SUMMARY) appendFileSync(process.env.GITHUB_STEP_SUMMARY, summary);
}
