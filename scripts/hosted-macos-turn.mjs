#!/usr/bin/env node
// Every job on a hosted macOS runner outside the release needs the two jobs that
// run this script (hosted-macos-turn.yml). Those runners are the account's
// scarcest; scripts/lib/hosted-macos-line.mjs says who gets them next, and why.
//
// `check` lets main and release work start at once and sends every other run to
// its line. `wait` runs only for the run at the front of a line, because the
// workflow queues the others without a runner: a waiting job holds one of the
// jobs the account may run at once (#1379). So the number of waiting runs changes
// neither the runners nor the API requests this takes.
//
// The wait can only delay checks. It never fails them: it ends after a limit, and
// the hosted macOS jobs then start.
import { appendFileSync } from "node:fs";
import { setTimeout as delay } from "node:timers/promises";
import { formatDuration, latestRunJobs } from "./lib/ci-queue-wait.mjs";
import { gitHubApi } from "./lib/github-api.mjs";
import { decideTurn, lastMove, releaseNeed } from "./lib/hosted-macos-line.mjs";
import { MERGE_QUEUE_BRANCH_PREFIX } from "./lib/main-merge-queue.mjs";
import { isReleaseTag } from "./lib/public-release-contract.mjs";

const PRIORITY_EVENTS = Object.freeze(["workflow_dispatch", "push", "merge_group"]);
// Pushes to main share one concurrency group, main's merge queue builds only a
// few entries at once, and even a batch of branch dispatches stays well below
// this, so every unfinished main or release run is among the newest runs of its
// event.
const RUNS_PER_EVENT = 50;
// Unfinished runs that have jobs. A main run still behind its concurrency group
// ("pending") has none, and it usually needs no hosted macOS runner at all, since
// the merge queue checked its commits before they landed.
const STARTED_RUN_STATUSES = new Set(["requested", "queued", "waiting", "in_progress"]);
const UNFINISHED_RUN_STATUSES = new Set(["pending", ...STARTED_RUN_STATUSES]);
const RELEASE_WORKFLOW = ".github/workflows/release.yml";
const PUBLIC_WORKFLOW = ".github/workflows/public-repository.yml";
const TURN_WORKFLOW = ".github/workflows/hosted-macos-turn.yml";
// The only main and release work: the release itself, and the public checks on
// main, on what its merge queue is about to put there (#1598), and on the
// release's exact tag. Everything else waits its turn:
// pull requests, dispatches on other branches (such as the checks the
// Dependabot jobs start), manual installer builds and measurements such as the
// release build rehearsal, also when they run on main.
const MAIN_AND_RELEASE_WORK = Object.freeze({
  [RELEASE_WORKFLOW]: (refName) => refName === "main",
  [PUBLIC_WORKFLOW]: (refName) =>
    refName === "main" || refName.startsWith(MERGE_QUEUE_BRANCH_PREFIX) || isReleaseTag(refName),
});
// A fix that a release waits for. Only the lead or a maintainer sets it
// (CONTRIBUTING.md). It is read at every check, so it also works on the run at
// the front; urgent-pull-request.yml starts a run again that stands further back.
export const URGENT_LABEL = "ci: urgent";
// While the repository has this label, the rule of the line is switched off
// (docs/maintainers/ci-switches.md). A label can be read at every look; the value
// of a repository variable is fixed when a job starts, and the workflow's token
// may not read it again.
export const SWITCH_LABEL = "ci: macos line off";
// The lines: urgent pull requests have their own, so that the runs in front of
// them in the other one can't hold them up. GitHub cancels the run that would be
// the 101st to wait in one, which would fail its checks, so from LINE_LIMIT on
// runs join a second line. The fronts of both still start one at a time.
export const LINES = Object.freeze({ ordinary: "line", overflow: "line-2", urgent: "urgent" });
export const LINE_LIMIT = 80;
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

/**
 * Whether the run belongs to an open pull request with the urgent label, read
 * now. It covers the checks a merge needs, not the pull request's other builds.
 */
export function isUrgent({ api, repository, workflow, pullRequest }) {
  if (workflow !== PUBLIC_WORKFLOW || !pullRequest) return false;
  const { state, labels } = api(`repos/${repository}/issues/${pullRequest}`);
  return state === "open" && labels.some((label) => label.name === URGENT_LABEL);
}

/** Whether the rule of the line is switched off now. */
export function isSwitchedOff({ api, repository }) {
  try {
    // GitHub finds a label in any letter case.
    api(`repos/${repository}/labels/${encodeURIComponent(SWITCH_LABEL)}`);
    return true;
  } catch (error) {
    // gh reports a missing label like this. Anything else is not an answer.
    if (/HTTP 404/.test(`${error?.stderr ?? ""}${messageOf(error)}`)) return false;
    throw error;
  }
}

/** The line a run joins that is neither main nor release work. */
export function lineFor({ api, repository, workflow, pullRequest }) {
  if (isUrgent({ api, repository, workflow, pullRequest })) return LINES.urgent;
  // Runs in a line are "pending"; so are a few that wait behind their own
  // concurrency group, which only makes this count higher.
  const waiting = api(`repos/${repository}/actions/runs?status=pending&per_page=1`)?.total_count;
  return waiting >= LINE_LIMIT ? LINES.overflow : LINES.ordinary;
}

/**
 * The part of decideTurn's state that GitHub knows; throws when it can't be read.
 * The switch is not part of it: waitForTurn reads that first and by itself, so
 * that it works while the rest can't be read.
 */
export function readState({ api, repository, workflow, pullRequest, runId, switchedOff = false }) {
  const remaining = api("rate_limit")?.resources?.core?.remaining;
  if (!Number.isFinite(remaining)) throw new Error("the API budget is unreadable");
  if (remaining < API_RESERVE) throw new Error(`only ${remaining} API requests remain this hour`);
  const listRuns = (query) => {
    const runs = api(`repos/${repository}/actions/runs?${query}&exclude_pull_requests=true`)?.workflow_runs;
    if (!Array.isArray(runs)) throw new Error(`the run listing (${query}) is incomplete`);
    return runs;
  };
  const withJobs = (run) => ({ run, jobs: latestRunJobs(api, repository, run.id) });

  // Dispatches first: a release that still has to get its runners decides alone.
  const dispatches = listRuns(`event=workflow_dispatch&per_page=${RUNS_PER_EVENT}`).filter(isPriorityRun);
  const releases = dispatches.filter((run) => run.path === RELEASE_WORKFLOW && UNFINISHED_RUN_STATUSES.has(run.status));
  // Releases run one at a time: one behind another asks for nothing until that ends.
  const unfinished = releases.find((run) => STARTED_RUN_STATUSES.has(run.status)) ?? releases[0];
  // The rule before yields to a release whatever its jobs do, so it doesn't read them.
  if (unfinished && switchedOff) return { release: { run: unfinished, jobs: [] } };
  const release = unfinished ? withJobs(unfinished) : null;
  if (release && releaseNeed(release)) return { release };
  // The rule before knew no urgent pull requests and no run before.
  if (!switchedOff && isUrgent({ api, repository, workflow, pullRequest })) return { release, urgent: true };

  const landings = ["push", "merge_group"].flatMap((event) =>
    listRuns(`event=${event}&per_page=${RUNS_PER_EVENT}`).filter(isPriorityRun),
  );
  const main = [...dispatches, ...landings]
    .filter((run) => run.path !== RELEASE_WORKFLOW && STARTED_RUN_STATUSES.has(run.status))
    .map(withJobs);
  if (switchedOff) return { release: null, main };
  // GitHub calls a run "queued" while one of its jobs waits for a runner, and
  // "pending" while it stands in the line.
  const ahead = listRuns("status=queued&per_page=100")
    .filter((run) => !isPriorityRun(run) && String(run.id) !== String(runId))
    .map(withJobs);
  return { release, urgent: false, main, movedAt: lastMove({ runs: [...dispatches, ...landings], main }), ahead };
}

const describe = ({ run, reason }) =>
  run ? `${run.name} run ${run.id} (${run.event} on ${run.head_branch}) ${reason}` : reason;

/**
 * Asks decideTurn until the run at the front may start, with `readSwitch()` for
 * whether the rule is switched off and `read(switchedOff)` for what else GitHub
 * knows. `askedAt` is when the run joined the line. Resolves with why it starts,
 * the time since it asked and the last reason of each run it waited for; it never
 * rejects.
 */
export async function waitForTurn({ readSwitch, read, askedAt, now = Date.now, sleep = delay, log = console.log }) {
  const frontSince = now();
  const heldBy = new Map();
  let problemSince = null;
  for (;;) {
    const times = { now: now(), askedAt, frontSince };
    let switchedOff = false;
    let decision;
    try {
      switchedOff = readSwitch();
      decision = decideTurn({ ...times, switchedOff, ...read(switchedOff) });
      problemSince = null;
    } catch (error) {
      problemSince ??= times.now;
      decision = decideTurn({ ...times, switchedOff, problem: messageOf(error), problemSince });
    }
    if (decision.start) return { because: decision.because, waitedMs: now() - askedAt, heldBy: [...heldBy.values()] };
    if (decision.run) heldBy.set(decision.run.id, decision);
    log(`${describe(decision)}; checking again in ${formatDuration(RECHECK_MS)}.`);
    await sleep(RECHECK_MS);
  }
}

const ENDED_BY_LIMIT = Object.freeze({
  front: "Stopped waiting: this run stood at the front of the line for the longest time allowed.",
  stalled: "Stopped waiting: neither main nor its merge queue has moved for a long time.",
  stuck: "Stopped waiting: the run that had its turn before has waited for a runner for a long time.",
  unreadable: "Stopped waiting: GitHub could not be read for a long time.",
});

/** The warning for a wait that a limit ended, or null. */
export function turnWarning({ because }) {
  return ENDED_BY_LIMIT[because] ? `${ENDED_BY_LIMIT[because]} Its hosted macOS jobs start now.` : null;
}

/** The step summary in Markdown. */
export function turnSummary(result) {
  const lines = ["### Hosted macOS turn", "", `The turn came ${formatDuration(result.waitedMs)} after this run asked for it.`, ""];
  if (result.because === "urgent") lines.push(`This pull request is labelled \`${URGENT_LABEL}\`, so it did not wait for others.`, "");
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
  check({ repository, event, refName, workflow, pullRequest }) {
    // In a called workflow GITHUB_WORKFLOW_REF names the calling workflow.
    // Without it main and release work can't be told apart, so the jobs start.
    if (!workflow || workflow === TURN_WORKFLOW) {
      console.log(`::warning::The calling workflow is unknown (${process.env.GITHUB_WORKFLOW_REF ?? "unset"}), so the hosted macOS jobs start now.`);
      return;
    }
    if (isMainOrReleaseWork({ event, workflow, refName })) {
      console.log(`This ${event} run of ${workflow} on ${refName} is main or release work, so its hosted macOS jobs never wait.`);
      return;
    }
    let line = LINES.ordinary;
    try {
      line = lineFor({ api: gitHubApi, repository, workflow, pullRequest });
    } catch (error) {
      console.log(`GitHub is unreadable, so this run joins the ordinary line: ${messageOf(error)}`);
    }
    console.log(line === LINES.urgent ? `This pull request is labelled "${URGENT_LABEL}".` : "This run joins the line for hosted macOS runners.");
    appendFileSync(process.env.GITHUB_OUTPUT, `line=${line}\nasked-at=${Date.now()}\n`);
  },

  async wait({ repository, workflow, pullRequest }) {
    const askedAt = Number(process.env.ASKED_AT || Number.NaN);
    if (!Number.isFinite(askedAt)) throw new Error("ASKED_AT must be the time the first job reported");
    const result = await waitForTurn({
      readSwitch: () => isSwitchedOff({ api: gitHubApi, repository }),
      read: (switchedOff) =>
        readState({ api: gitHubApi, repository, workflow, pullRequest, runId: process.env.GITHUB_RUN_ID, switchedOff }),
      askedAt,
    });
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
  await MODES[mode]({
    repository,
    event,
    refName,
    workflow: workflowPath(process.env.GITHUB_WORKFLOW_REF),
    pullRequest: process.env.PULL_REQUEST || null,
  });
}
