#!/usr/bin/env node
// Every job on a hosted macOS runner outside the release needs the two jobs that
// run this script (hosted-macos-turn.yml). Those runners are the account's
// scarcest; scripts/lib/hosted-macos-line.mjs says who gets them next, and why.
//
// `check` lets main and release work start at once and sends every other run to
// its line. A merge queue entry gets a line of its own only while the release
// asks for runners first (#2866). `wait` runs only for the run at the front of a
// line, because the workflow queues the others without a runner: a waiting job
// holds one of the jobs the account may run at once (#1379). So the number of
// waiting runs changes neither the runners nor the API requests this takes.
//
// The wait can only delay checks. It never fails them: it ends after a limit, and
// the hosted macOS jobs then start. A run after the merge (after-merge.yml)
// stands in a line of its own, so that it can see while it waits that one of its
// own jobs failed, or that a newer push's run waits behind it; it then stops,
// and its hosted macOS jobs don't start (afterMergeStop, #2866).
import { appendFileSync } from "node:fs";
import { setTimeout as delay } from "node:timers/promises";
import { formatDuration, latestRunJobs } from "./lib/ci-queue-wait.mjs";
import { gitHubApi } from "./lib/github-api.mjs";
import { repositoryHasLabel } from "./lib/github-labels.mjs";
import {
  afterMergeStop,
  decideQueueTurn,
  decideTurn,
  lastMove,
  releaseAsksFirst,
  releaseNeed,
} from "./lib/hosted-macos-line.mjs";
import { MERGE_QUEUE_BRANCH_PREFIX } from "./lib/main-merge-queue.mjs";
import { isReleaseTag } from "./lib/public-release-contract.mjs";

export const PRIORITY_EVENTS = Object.freeze(["workflow_dispatch", "push", "merge_group"]);
// Pushes to main share one concurrency group, main's merge queue builds only a
// few entries at once, and even a batch of branch dispatches stays well below
// this, so every unfinished main or release run is among the newest runs of its
// event.
export const RUNS_PER_EVENT = 50;
// Unfinished runs that have jobs. A main run still behind its concurrency group
// ("pending") has none, and it usually needs no hosted macOS runner at all, since
// the merge queue checked its commits before they landed.
export const STARTED_RUN_STATUSES = new Set(["requested", "queued", "waiting", "in_progress"]);
const UNFINISHED_RUN_STATUSES = new Set(["pending", ...STARTED_RUN_STATUSES]);
const RELEASE_WORKFLOW = ".github/workflows/release.yml";
const PUBLIC_WORKFLOW = ".github/workflows/public-repository.yml";
const TURN_WORKFLOW = ".github/workflows/hosted-macos-turn.yml";
export const AFTER_MERGE_WORKFLOW = ".github/workflows/after-merge.yml";
// The only main and release work: the release itself, and the public checks on
// main, on what its merge queue is about to put there (#1598), and on the
// release's exact tag. Everything else waits its turn:
// pull requests, dispatches on other branches (such as the checks the
// Dependabot jobs start) and manual builds such as the installer's or a QA
// control plane, also when they run on main.
const MAIN_AND_RELEASE_WORK = Object.freeze({
  [RELEASE_WORKFLOW]: (refName) => refName === "main",
  [PUBLIC_WORKFLOW]: (refName) =>
    refName === "main" || refName.startsWith(MERGE_QUEUE_BRANCH_PREFIX) || isReleaseTag(refName),
});
// While the repository has this label, the rule of the line is switched off
// (docs/maintainers/ci-switches.md). A label can be read at every look; the value
// of a repository variable is fixed when a job starts, and the workflow's token
// may not read it again.
export const SWITCH_LABEL = "ci: macos line off";
// The lines. GitHub cancels the run that would be the 101st to wait in one, which
// would fail its checks, so from LINE_LIMIT on runs join a second line. The
// fronts of both still start one at a time.
export const LINES = Object.freeze({ ordinary: "line", overflow: "line-2" });
export const LINE_LIMIT = 80;
// A merge queue entry that lets a release go first waits in a line of its own,
// named after its run (#2866).
export const QUEUE_LINE_PREFIX = "release-first-";
// A run after the merge waits in a line of its own, named after its run: in the
// shared line it would wait without a runner, where nothing it does can see
// that it should stop. after-merge.yml runs one at a time, so this holds at
// most one Linux job.
export const AFTER_MERGE_LINE_PREFIX = "after-merge-";
export const RECHECK_MS = 2 * 60_000;
// Every workflow run of the repository shares GITHUB_TOKEN's hourly API budget
// (5,000 requests here). Below this many, a check reads nothing and leaves the
// rest to push and release runs.
export const API_RESERVE = 300;

const messageOf = (error) => (error instanceof Error ? error.message : String(error));

/**
 * Whether a push, merge queue or dispatch run of `workflow` (its path in the
 * repository) on `refName` is main or release work. Pull request runs never are.
 */
export function isMainOrReleaseWork({ event, workflow, refName }) {
  if (!PRIORITY_EVENTS.includes(event)) return false;
  return MAIN_AND_RELEASE_WORK[workflow]?.(refName ?? "") ?? false;
}
const isPriorityRun = (run) =>
  isMainOrReleaseWork({ event: run?.event, workflow: run?.path, refName: run?.head_branch });

/** The workflow's path in its repository, from GITHUB_WORKFLOW_REF (owner/name/path@ref). */
export function workflowPath(workflowRef) {
  return workflowRef?.match(/^[^/]+\/[^/]+\/(.+?)@/)?.[1] ?? null;
}

/** Whether the rule of the line is switched off now. */
export function isSwitchedOff({ api, repository }) {
  return repositoryHasLabel({ api, repository, name: SWITCH_LABEL });
}

/** The line a run joins that is neither main nor release work. */
export function lineFor({ api, repository }) {
  // Runs in a line are "pending"; so are a few that wait behind their own
  // concurrency group, which only makes this count higher.
  const waiting = api(`repos/${repository}/actions/runs?status=pending&per_page=1`)?.total_count;
  return waiting >= LINE_LIMIT ? LINES.overflow : LINES.ordinary;
}

/**
 * Reads runs and their jobs; throws when GitHub can't be read or fewer than
 * `reserve` requests remain this hour.
 */
export function reader({ api, repository, reserve = API_RESERVE }) {
  const remaining = api("rate_limit")?.resources?.core?.remaining;
  if (!Number.isFinite(remaining)) throw new Error("the API budget is unreadable");
  if (remaining < reserve) throw new Error(`only ${remaining} API requests remain this hour`);
  const listRuns = (query) => {
    const runs = api(`repos/${repository}/actions/runs?${query}&exclude_pull_requests=true`)?.workflow_runs;
    if (!Array.isArray(runs)) throw new Error(`the run listing (${query}) is incomplete`);
    return runs;
  };
  const withJobs = (run) => ({ run, jobs: latestRunJobs(api, repository, run.id) });
  return { listRuns, withJobs };
}

// The main and release dispatches, and the release that runs or is next.
// Releases run one at a time: one behind another asks for nothing until that ends.
function readDispatches({ listRuns }) {
  const dispatches = listRuns(`event=workflow_dispatch&per_page=${RUNS_PER_EVENT}`).filter(isPriorityRun);
  const releases = dispatches.filter((run) => run.path === RELEASE_WORKFLOW && UNFINISHED_RUN_STATUSES.has(run.status));
  return { dispatches, unfinished: releases.find((run) => STARTED_RUN_STATUSES.has(run.status)) ?? releases[0] };
}

/**
 * The unfinished release with its jobs, or null, for decideQueueTurn; throws
 * when it can't be read.
 */
export function readRelease({ api, repository }) {
  const read = reader({ api, repository });
  const { unfinished } = readDispatches(read);
  return { release: unfinished ? read.withJobs(unfinished) : null };
}

/**
 * The part of decideTurn's state that GitHub knows; throws when it can't be read.
 * The switch is not part of it: waitForTurn reads that first and by itself, so
 * that it works while the rest can't be read.
 */
export function readState({ api, repository, runId, switchedOff = false }) {
  const { listRuns, withJobs } = reader({ api, repository });
  // Dispatches first: a release that still has to get its runners decides alone.
  const { dispatches, unfinished } = readDispatches({ listRuns });
  // The rule before yields to a release whatever its jobs do, so it doesn't read them.
  if (unfinished && switchedOff) return { release: { run: unfinished, jobs: [] } };
  const release = unfinished ? withJobs(unfinished) : null;
  if (release && releaseNeed(release)) return { release };

  const landings = ["push", "merge_group"].flatMap((event) =>
    listRuns(`event=${event}&per_page=${RUNS_PER_EVENT}`).filter(isPriorityRun),
  );
  const main = [...dispatches, ...landings]
    .filter((run) => run.path !== RELEASE_WORKFLOW && STARTED_RUN_STATUSES.has(run.status))
    .map(withJobs);
  // The rule before doesn't wait for the runs that had their turn before.
  if (switchedOff) return { release: null, main };
  // GitHub calls a run "queued" while one of its jobs waits for a runner, and
  // "pending" while it stands in the line.
  const ahead = listRuns("status=queued&per_page=100")
    .filter((run) => !isPriorityRun(run) && String(run.id) !== String(runId))
    .map(withJobs);
  return { release, main, movedAt: lastMove({ runs: [...dispatches, ...landings], main }), ahead };
}

/**
 * What afterMergeStop reads besides the times, each when it asks: this run's own
 * jobs, the newer push runs of after-merge.yml that wait behind it, and when the
 * newest of its runs that passed ended. Throws when GitHub can't be read or
 * fewer than API_RESERVE requests remain this hour.
 */
export function readAfterMerge({ api, repository, runId }) {
  reader({ api, repository });
  const runs = (query) => {
    const listing = api(`repos/${repository}/actions/workflows/after-merge.yml/runs?${query}`)?.workflow_runs;
    if (!Array.isArray(listing)) throw new Error(`the listing of the runs after the merge (${query}) is incomplete`);
    return listing;
  };
  return {
    jobs: () => latestRunJobs(api, repository, runId),
    newer: () => runs("event=push&status=pending&per_page=10").filter((run) => Number(run.id) > Number(runId)),
    lastPassedAt: () => Date.parse(runs("branch=main&status=success&per_page=1")[0]?.updated_at ?? ""),
  };
}

const describe = ({ run, reason }) =>
  run ? `${run.name} run ${run.id} (${run.event} on ${run.head_branch}) ${reason}` : reason;

/**
 * Asks `decide` (decideTurn, or decideQueueTurn for a merge queue entry) until
 * the run may start, with `readSwitch()` for whether the rule is switched off and
 * `read(switchedOff)` for what else GitHub knows. `askedAt` is when the run
 * asked. `stop(now)` (afterMergeStop for a run after the merge) can end the
 * wait without a turn, also when the turn has come; a look at it that fails
 * changes nothing else. Resolves with why it starts, or `stopped`, the time
 * since it asked and the last reason of each run it waited for; it never
 * rejects.
 */
export async function waitForTurn({
  readSwitch,
  read,
  askedAt,
  decide = decideTurn,
  stop = () => null,
  recheckMs = RECHECK_MS,
  now = Date.now,
  sleep = delay,
  log = console.log,
}) {
  const frontSince = now();
  const heldBy = new Map();
  let problemSince = null;
  for (;;) {
    const times = { now: now(), askedAt, frontSince };
    let switchedOff = false;
    let decision;
    try {
      switchedOff = readSwitch();
      decision = decide({ ...times, switchedOff, ...read(switchedOff) });
      problemSince = null;
    } catch (error) {
      problemSince ??= times.now;
      decision = decide({ ...times, switchedOff, problem: messageOf(error), problemSince });
    }
    let stopped = null;
    try {
      stopped = stop(times.now);
    } catch (error) {
      log(`Could not read whether this run stops waiting: ${messageOf(error)}`);
    }
    if (stopped) return { stopped, because: stopped.stop, waitedMs: now() - askedAt, heldBy: [...heldBy.values()] };
    if (decision.start) return { because: decision.because, waitedMs: now() - askedAt, heldBy: [...heldBy.values()] };
    if (decision.run) heldBy.set(decision.run.id, decision);
    log(`${describe(decision)}; checking again in ${formatDuration(recheckMs)}.`);
    await sleep(recheckMs);
  }
}

const ENDED_BY_LIMIT = Object.freeze({
  front: "Stopped waiting: this run stood at the front of the line for the longest time allowed.",
  stalled: "Stopped waiting: neither main nor its merge queue has moved for a long time.",
  stuck: "Stopped waiting: the run that had its turn before has waited for a runner for a long time.",
  unreadable: "Stopped waiting: GitHub could not be read for a long time.",
  release: "Stopped letting the release go first: it has had the longest time allowed.",
  unread: "Did not wait for the release: GitHub could not be read.",
});

/** The warning for a wait that a limit ended, or null. */
export function turnWarning({ because }) {
  return ENDED_BY_LIMIT[because] ? `${ENDED_BY_LIMIT[because]} Its hosted macOS jobs start now.` : null;
}

const STOPPED = Object.freeze({
  failed: ({ jobs }) =>
    `Stopped waiting: this run's own checks did not pass (${jobs.join(", ")}). Its hosted macOS jobs don't run, so its result and its report come now; the next run after the merge checks the same commits. To check this commit again, re-run all its jobs: a rerun of the failed jobs alone leaves the hosted macOS jobs skipped.`,
  "gave-way": ({ run }) =>
    `Gave way to run [${run.id}](${run.html_url}), which waits behind this one and checks every commit since the last run that passed. This run is cancelled and reports nothing.`,
});

/** The step summary in Markdown. */
export function turnSummary(result) {
  if (result.stopped) {
    return `### Hosted macOS turn\n\nAfter ${formatDuration(result.waitedMs)} in line: ${STOPPED[result.stopped.stop](result.stopped)}\n`;
  }
  const lines = ["### Hosted macOS turn", "", `The turn came ${formatDuration(result.waitedMs)} after this run asked for it.`, ""];
  if (result.heldBy.length > 0) {
    lines.push("At the front of the line it waited for:", "");
    for (const { run, reason } of result.heldBy) {
      lines.push(`- ${run.name} run [${run.id}](${run.html_url}) (${run.event} on \`${run.head_branch}\`) ${reason}`);
    }
    lines.push("");
  }
  if (result.because === "switched off") lines.push(`The rule of the line is switched off by the label \`${SWITCH_LABEL}\`.`, "");
  const warning = turnWarning(result);
  if (warning) lines.push(warning);
  return `${lines.join("\n").trimEnd()}\n`;
}

const MODES = Object.freeze({
  check({ repository, event, refName, workflow }) {
    // In a called workflow GITHUB_WORKFLOW_REF names the calling workflow.
    // Without it main and release work can't be told apart, so the jobs start.
    if (!workflow || workflow === TURN_WORKFLOW) {
      console.log(`::warning::The calling workflow is unknown (${process.env.GITHUB_WORKFLOW_REF ?? "unset"}), so the hosted macOS jobs start now.`);
      return;
    }
    if (workflow === AFTER_MERGE_WORKFLOW) {
      console.log("This run after the merge waits for its turn in a line of its own.");
      appendFileSync(process.env.GITHUB_OUTPUT, `line=${AFTER_MERGE_LINE_PREFIX}${process.env.GITHUB_RUN_ID || Date.now()}\nasked-at=${Date.now()}\n`);
      return;
    }
    if (isMainOrReleaseWork({ event, workflow, refName })) {
      if (event !== "merge_group") {
        console.log(`This ${event} run of ${workflow} on ${refName} is main or release work, so its hosted macOS jobs never wait.`);
        return;
      }
      let needed;
      try {
        const { release } = readRelease({ api: gitHubApi, repository });
        needed = release && releaseAsksFirst(release);
      } catch (error) {
        console.log(`GitHub is unreadable, so this merge queue run starts its hosted macOS jobs now: ${messageOf(error)}`);
        return;
      }
      if (!needed) {
        console.log("No release asks for hosted macOS runners, so this merge queue run starts its hosted macOS jobs now.");
        return;
      }
      console.log(`The release ${needed}, so this merge queue run lets it have the hosted macOS runners first.`);
      // A line of its own: the entries of the merge queue don't wait for each other.
      appendFileSync(process.env.GITHUB_OUTPUT, `line=${QUEUE_LINE_PREFIX}${process.env.GITHUB_RUN_ID || Date.now()}\nasked-at=${Date.now()}\n`);
      return;
    }
    let line = LINES.ordinary;
    try {
      line = lineFor({ api: gitHubApi, repository });
    } catch (error) {
      console.log(`GitHub is unreadable, so this run joins the ordinary line: ${messageOf(error)}`);
    }
    console.log("This run joins the line for hosted macOS runners.");
    appendFileSync(process.env.GITHUB_OUTPUT, `line=${line}\nasked-at=${Date.now()}\n`);
  },

  async wait({ repository, event, refName, workflow }) {
    const askedAt = Number(process.env.ASKED_AT || Number.NaN);
    if (!Number.isFinite(askedAt)) throw new Error("ASKED_AT must be the time the first job reported");
    const queueEntry = event === "merge_group" && isMainOrReleaseWork({ event, workflow, refName });
    const runId = process.env.GITHUB_RUN_ID;
    const afterMerge = workflow === AFTER_MERGE_WORKFLOW;
    const attempt = Number(process.env.GITHUB_RUN_ATTEMPT);
    const result = await waitForTurn({
      readSwitch: () => isSwitchedOff({ api: gitHubApi, repository }),
      read: queueEntry
        ? () => readRelease({ api: gitHubApi, repository })
        : (switchedOff) => readState({ api: gitHubApi, repository, runId, switchedOff }),
      decide: queueEntry ? decideQueueTurn : decideTurn,
      ...(afterMerge
        ? { stop: (now) => afterMergeStop({ now, askedAt, event, attempt, ...readAfterMerge({ api: gitHubApi, repository, runId }) }) }
        : {}),
      askedAt,
    });
    const summary = turnSummary(result);
    console.log(summary);
    const warning = turnWarning(result);
    if (warning) console.log(`::warning::${warning}`);
    if (process.env.GITHUB_STEP_SUMMARY) appendFileSync(process.env.GITHUB_STEP_SUMMARY, summary);
    // The public checks skip their hosted macOS jobs for either, and cancel the
    // run that gave way.
    if (result.stopped) appendFileSync(process.env.GITHUB_OUTPUT, `stop=${result.stopped.stop}\n`);
  },
});

if (import.meta.main) {
  const { GITHUB_REPOSITORY: repository, GITHUB_EVENT_NAME: event, GITHUB_REF_NAME: refName } = process.env;
  const [mode, ...rest] = process.argv.slice(2);
  if (!repository || !event || !refName || !Object.hasOwn(MODES, mode ?? "") || rest.length > 0) {
    console.error("Usage: GITHUB_REPOSITORY=… GITHUB_EVENT_NAME=… GITHUB_REF_NAME=… node scripts/hosted-macos-turn.mjs check|wait");
    process.exit(1);
  }
  await MODES[mode]({
    repository,
    event,
    refName,
    workflow: workflowPath(process.env.GITHUB_WORKFLOW_REF),
  });
}
