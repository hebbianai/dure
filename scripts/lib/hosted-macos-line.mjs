// Who may start jobs on the account's few hosted macOS runners next (#836, #1598).
//
// Main and release work never stands in the line: the release, and the public
// checks on main, on what its merge queue is about to put there and on a release
// tag. Only an entry of the merge queue lets a release that still has to get its
// runners go first (decideQueueTurn, #2866). Every other run stands in one line,
// oldest first, and the run at its front asks decideTurn() until it may start.
// The next run then comes to the front.
//
// It starts when neither a release, nor main or its merge queue, nor the run that
// had its turn before still has to get a hosted macOS runner. That last part is
// what keeps the line short: pull requests that all found the way free at the
// same moment used to put 28 jobs in front of the merge queue's next entry.
//
// decideTurn() is pure. scripts/hosted-macos-turn.mjs reads the state it judges.
// Maintainers can switch this rule off without a merge, back to the one before it
// (docs/maintainers/ci-switches.md): a revert would have to wait in the very line
// that it repairs.
import { jobIsWaiting } from "./ci-queue-wait.mjs";

// The public checks' job that calls the turn. Their plan skips it when the
// change needs no hosted macOS job, and GitHub then lists it under this name; a
// turn that runs is listed as "<name> / <job>" instead.
export const TURN_JOB_NAME = "Hosted macOS turn";
// Main's merge queue, main and a run that had its turn go first as long as
// something moves. After this long without it, waiting helps nobody: GitHub has
// left a job without a runner for more than two hours with no macOS job running
// anywhere (v0.2.112). An unreadable state gets the same time since the run asked.
export const STALL_LIMIT_MS = 90 * 60_000;
// One failed look says nothing about the runs ahead, so an unreadable state ends
// no wait before it has lasted this long at the front.
export const UNREADABLE_MS = 10 * 60_000;
// The longest a run stands at the front. GitHub ends a job on a hosted runner
// after six hours, which would fail the run's checks.
export const FRONT_LIMIT_MS = 5 * 60 * 60_000;

const isHostedMacos = (job) =>
  Array.isArray(job?.labels) && job.labels.some((label) => /^macos-/i.test(label));
const reachedRunner = (job) => Boolean(job?.runner_name);
const turnSkipped = (job) => job?.name === TURN_JOB_NAME && job.conclusion === "skipped";
const timeOf = (value) => Date.parse(value ?? "") || 0;
const waitingMacosJobs = (jobs) => jobs.filter((job) => isHostedMacos(job) && jobIsWaiting(job));

// The release's parallel build stage on hosted macOS runners (#5257). All
// three queue together after `version`; its Linux supply runs on hosted Linux
// since #2866.
export const RELEASE_BUILD_JOBS = Object.freeze(["macos-hmux", "macos-backend", "build"]);

/**
 * Why an unfinished release still has to get a hosted macOS runner, or null. It
 * asks for them in stages, and GitHub lists a stage's jobs only once they are
 * queued, so it goes first until every job of its last stage, the parallel
 * builds, has its runner. The rest of a release, an hour or more, needs no
 * others (the wiring test checks this), but for an entitled build's launch
 * check (#1441): its jobs come after the build, and while they wait for
 * runners the release goes first again.
 */
export function releaseNeed({ jobs }) {
  const builds = jobs.filter((job) => RELEASE_BUILD_JOBS.includes(job.name));
  // A build that waits for an approval may be listed without its labels.
  const unlabelled = builds.some((job) => jobIsWaiting(job) && !job.labels?.length);
  if (unlabelled || waitingMacosJobs(jobs).length > 0) return "has hosted macOS jobs waiting for a runner";
  return RELEASE_BUILD_JOBS.every((name) => builds.some((job) => job.name === name))
    ? null
    : "has not queued its builds yet";
}

// The longest a merge queue entry lets a release go first. A queue job that got
// its runner before the release asked keeps it, and the longest of those, the
// Desktop checks, takes about 17 minutes.
export const RELEASE_FIRST_LIMIT_MS = 30 * 60_000;

/**
 * Why a merge queue entry lets the release go first, or null (#2866): a hosted
 * macOS job of the release waits for a runner, or the release is about to queue
 * its builds while none of its jobs holds a hosted macOS runner. GitHub gives a
 * free runner to the job that has waited longest, so only entries that hold
 * back before the builds are queued leave runners free for them. Not while one
 * of the release's jobs runs on a Mac (a full verification holds one for hours),
 * and not while its build waits for a person's approval: no runner is needed
 * for either, so holding back helps nobody.
 */
export function releaseAsksFirst({ jobs }) {
  if (waitingMacosJobs(jobs).length > 0) return "has hosted macOS jobs waiting for a runner";
  if (RELEASE_BUILD_JOBS.every((name) => jobs.some((job) => job.name === name))) return null;
  if (jobs.some((job) => isHostedMacos(job) && reachedRunner(job) && job.status !== "completed")) return null;
  return "is about to queue its builds";
}

/**
 * Whether a merge queue entry starts its hosted macOS jobs now (#2866). A new
 * version goes out as soon as it is built, so the release gets the runners
 * first. With five entries building at once, their jobs took all five runners:
 * v0.2.155 waited 14 minutes for a runner before its build. An entry waits only
 * while releaseAsksFirst() names a reason, and at most RELEASE_FIRST_LIMIT_MS
 * since it asked. A look that failed has found nothing, so the entry starts.
 *
 * `state` is { now, askedAt, switchedOff } with `release` (as for decideTurn) or
 * `problem`. Answers like decideTurn; `because` is "turn", "release" (the limit),
 * "unread" or "switched off".
 */
export function decideQueueTurn(state) {
  if (state.switchedOff) return { start: true, because: "switched off" };
  if (state.problem) return { start: true, because: "unread" };
  const reason = state.release && releaseAsksFirst(state.release);
  if (!reason) return { start: true, because: "turn" };
  if (state.now - state.askedAt >= RELEASE_FIRST_LIMIT_MS) return { start: true, because: "release" };
  return { start: false, run: state.release.run, reason };
}

// A run after the merge (after-merge.yml) that has waited this long for its
// turn gives way to a newer push's run that waits behind it in the workflow's
// concurrency group: that one covers every commit since the last run that
// passed, so this run's commits are checked there (#2866).
export const GIVE_WAY_AFTER_MS = 60 * 60_000;
// Only while one passed this recently, so that while main moves faster than
// hosted macOS runners free up, its macOS checks still run now and then.
export const GIVE_WAY_WHILE_PASSED_MS = 3 * 60 * 60_000;
// A job that ended so, other than the turn's own, means the run has failed.
const NOT_PASSED = new Set(["failure", "cancelled", "timed_out"]);

/**
 * Whether a run after the merge stops waiting for its turn, and so never
 * starts its hosted macOS jobs (#2866). `attempt` is the run's attempt number;
 * `jobs()` reads the run's own jobs, `newer()` the newer push runs of
 * after-merge.yml that wait to start, and `lastPassedAt()` when the newest of
 * its runs that passed ended (NaN if none). Each is read only when needed.
 *
 * Answers null, { stop: "failed", jobs } when one of its own jobs has already
 * failed or was cancelled (the run has failed, and its report goes out at once
 * instead of after the line), or { stop: "gave-way", run } when it has waited
 * GIVE_WAY_AFTER_MS since it asked, a newer push's run waits, and a run passed
 * in the last GIVE_WAY_WHILE_PASSED_MS. Only the first attempt of a push gives
 * way: a dispatch and a rerun stand in groups of their own, which nothing
 * replaces.
 */
export function afterMergeStop({ now, askedAt, event, attempt, jobs, newer, lastPassedAt }) {
  const failed = jobs().filter((job) => NOT_PASSED.has(job.conclusion) && !job.name.includes(TURN_JOB_NAME));
  if (failed.length > 0) return { stop: "failed", jobs: failed.map((job) => job.name) };
  if (event !== "push" || attempt !== 1 || now - askedAt < GIVE_WAY_AFTER_MS) return null;
  const [run] = newer();
  if (!run || !(now - lastPassedAt() < GIVE_WAY_WHILE_PASSED_MS)) return null;
  return { stop: "gave-way", run };
}

/** Why an unfinished main or queue run still needs a hosted macOS runner, or null. */
function needOf({ jobs }) {
  // Its plan selected no hosted macOS job.
  if (jobs.some(turnSkipped)) return null;
  if (waitingMacosJobs(jobs).length > 0) return "has hosted macOS jobs waiting for a runner";
  // These workflows queue all their hosted macOS jobs at once (the wiring test
  // checks this), so one that reached a runner means that all of them are listed.
  if (!jobs.some((job) => isHostedMacos(job) && reachedRunner(job))) return "has not started its hosted macOS jobs yet";
  return null;
}

/**
 * When main or its merge queue last moved: a commit landed (each starts a push
 * run), a run started or started again, or one of their hosted macOS jobs was
 * queued or got a runner. `runs` are their newest runs in any state, `main` the
 * unfinished ones with jobs.
 */
export function lastMove({ runs, main }) {
  return Math.max(
    0,
    ...runs.flatMap((run) => [timeOf(run.created_at), timeOf(run.run_started_at)]),
    ...main.flatMap(({ jobs }) =>
      jobs
        .filter((job) => isHostedMacos(job) && job.conclusion !== "skipped")
        .flatMap((job) => [timeOf(job.created_at), reachedRunner(job) ? timeOf(job.started_at) : 0]),
    ),
  );
}

/**
 * Whether the run at the front of the line starts its hosted macOS jobs now.
 *
 * `state`:
 * - `now`, and `frontSince`, when the run came to the front;
 * - `askedAt`, when it joined the line;
 * - `switchedOff`, whether the rule is switched off, also next to a `problem`;
 * - `problem`, why GitHub could not be read, and `problemSince`, or else:
 * - `release`, the unfinished release with its jobs, or null;
 * - `main`, the unfinished main and queue runs with their jobs, and `movedAt`
 *   (see lastMove);
 * - `ahead`, the other runs that wait for a runner, with their jobs. Only runs
 *   that had their turn can: the ones behind in the line have no such job yet.
 *
 * Answers { start: true, because } or { start: false, run, reason }, with run
 * null when no run is to blame. `because` is "turn", or the limit that ended the
 * wait: "front", "stalled" (main and its queue), "stuck" (the run before),
 * "unreadable", or "switched off".
 */
export function decideTurn(state) {
  const { now } = state;
  if (now - state.frontSince >= FRONT_LIMIT_MS) return { start: true, because: "front" };
  if (state.problem) {
    const lasted = now - state.problemSince >= UNREADABLE_MS;
    // Switched off, the rule must not hold anyone for what can't be read.
    const limit = state.switchedOff ? UNREADABLE_MS : STALL_LIMIT_MS;
    if ((lasted || state.switchedOff) && now - state.askedAt >= limit) return { start: true, because: "unreadable" };
    return { start: false, run: null, reason: `The check failed: ${state.problem}` };
  }
  if (state.switchedOff) {
    // The rule until #1598: yield to a release for 5 hours and to main and its
    // queue for 90 minutes, both since the run asked, and to no other run.
    const waited = now - state.askedAt;
    const holder = state.release
      ? waited < FRONT_LIMIT_MS && { run: state.release.run, reason: "has not finished" }
      : waited < STALL_LIMIT_MS && state.main.map((entry) => ({ run: entry.run, reason: needOf(entry) })).find(({ reason }) => reason);
    return holder ? { start: false, ...holder } : { start: true, because: "switched off" };
  }
  const needed = state.release && releaseNeed(state.release);
  if (needed) return { start: false, run: state.release.run, reason: needed };

  let because = "turn";
  for (const entry of state.main) {
    const reason = needOf(entry);
    if (!reason) continue;
    if (now - state.movedAt < STALL_LIMIT_MS) return { start: false, run: entry.run, reason };
    because = "stalled";
  }
  for (const { run, jobs } of state.ahead) {
    const waiting = waitingMacosJobs(jobs);
    if (waiting.length === 0) continue;
    if (now - Math.min(...waiting.map((job) => timeOf(job.created_at))) < STALL_LIMIT_MS) {
      return { start: false, run, reason: "had its turn before and still waits for a hosted macOS runner" };
    }
    if (because === "turn") because = "stuck";
  }
  return { start: true, because };
}
