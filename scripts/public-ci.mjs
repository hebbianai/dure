#!/usr/bin/env node
// Public CI has a documentation-only fast path. Every push, including a
// maintainer's push to main, every pull request and every merge queue entry is
// planned from its complete change; any code scope runs all public suites that
// build no Rust, and the Rust workspace jobs (Hmux, app core, the desktop app, the
// relay, the shared protocol, the phone and the process sampler) run when a
// scope their gate verifies changes.
// A change that selects no job on a hosted macOS runner does not wait for one.
// This adapter does not invent a second path classifier.
//
// Pushes to main share one concurrency group: one push run runs, one waits, and
// a newer push replaces the waiting run. Push and dispatch runs therefore check
// from the newest earlier main commit that a successful run of this workflow
// already checked, not from their own before..after range, so the range of a
// replaced run is checked by the run that replaced it. A failed or cancelled
// run never advances that base. When GitHub can't be read, nothing counts as checked.
//
// A change waits for the long tests that cover its files themselves. Those it only
// reaches, through a dependency or a shared file, run on main after the merge
// (LONG_JOBS, after-merge.yml). Such a run starts from the newest commit that an
// earlier one of its own passed on. A dispatch on main or on a release's tag leaves
// the long tests to those runs as well, so that a red one holds up no release.
//
// A merge queue entry is planned from the commit it was put on top of: main, or
// the entry ahead of it. It then repeats nothing the entry ahead checks, so the
// queue must require every entry to pass (grouping strategy ALLGREEN): an entry
// that passes says nothing about a failed one below it (#1598).
//
// For the same reason a queue run counts as a check of its commit on main only
// on top of a checked commit. From the newest checked one, the base moves up
// through the commits whose queue run compared with exactly their parent. When
// that reaches the pushed commit, the push run repeats no code check; a commit
// that skipped the queue stops it there, and the push run checks the rest.
//
// A maintainer's pull request, from a branch of this repository and not opened by
// Dependabot, runs only the quick checks:
// documentation, the store steps, types and lint, and the JavaScript suites. Its
// Rust and macOS jobs run in its merge queue entry and on main (the Dure lead,
// 2026-12-21, #2866: the account's hosted machines were full of pull request runs
// while the queue's waited for one). A fork's pull request runs every check, for
// nobody else runs its code before a maintainer queues it, and so does Dependabot's,
// whose updates of dependencies fail on the Rust that uses them.
//
// A pull request leaves the checks that need a hosted macOS runner to its merge
// queue entry, unless somebody asks for them with a label
// (lib/pull-request-macos-checks.mjs). On a maintainer's pull request the label
// brings back every check the quick ones leave out. Only pull requests do: their runs are
// evidence for no commit of main, and every other event runs the ones it waits for.
// Linux formats and lints the same code on a fork's pull request (runLinuxLints), and
// in every run but a maintainer's pull request, so that a commit is never released
// past a lint nobody ran.
//
// The plan also names the commit it verifiably compared against, so checks
// relative to a base (the god-file growth check) measure the same change. A
// run that could not compare has no base and runs those checks without one.
import { execFileSync } from "node:child_process";
import { appendFileSync } from "node:fs";
import { latestRunJobs } from "./lib/ci-queue-wait.mjs";
import { withoutLocalGitOverrides } from "./lib/git-environment.mjs";
import { cacheHashes, externalLockEntries, readMainCaches, removeReplacedCopies } from "./lib/main-caches.mjs";
import { gitHubApi } from "./lib/github-api.mjs";
import { entryReplaced, mergeQueueEntryBase, mergeQueueEntryPullRequest, queueBranchCommits } from "./lib/main-merge-queue.mjs";
import { isReleaseTag } from "./lib/public-release-contract.mjs";
import { howToAskForMacosChecks, macosRequest } from "./lib/pull-request-macos-checks.mjs";
import { replaceVersion, VERSION_FILES } from "./lib/release-version.mjs";
import {
  classifyChangedPaths,
  gitDiffNameOnlyArgs,
  onSensitiveGround,
  parseNullDelimitedGitPaths,
  suiteOwnsPath,
} from "./lib/push-gate-scope.mjs";

const COMMIT_SHA = /^[0-9a-f]{40}$/i;
// Every other event runs all checks that its ref has.
const COMPARED_EVENTS = Object.freeze(["push", "pull_request", "merge_group"]);
const WORKFLOW_FILE = "public-repository.yml";
// Calls the workflow above on a push to main for the jobs no change waited for.
const AFTER_MERGE_WORKFLOW_FILE = "after-merge.yml";
const AFTER_MERGE = "after-merge";
// Both events check whitespace from the push base, and a dispatch runs every check
// a change can wait for but the long tests, which have a run of their own on main,
// so a successful run of either on main is evidence for its head commit. The lookup reads the newest successful runs of each event, and of the
// merge queue.
const CHECKED_MAIN_EVENTS = Object.freeze(["push", "workflow_dispatch"]);
const CHECKED_RUNS_PER_EVENT = 100;
// How many commits before head the first-parent history is searched for one of
// those runs' commits.
const PUSH_BASE_SEARCH_DEPTH = 500;
// Classifier scopes whose change selects each Rust workspace job. Each key is
// also that job's plan output (runHmuxChecks -> run_hmux_checks).
export const RUST_JOB_SCOPES = Object.freeze({
  runHmuxChecks: Object.freeze(["hmux-core", "hmux-mobile-compat", "terminal-state-protocol"]),
  runAppChecks: Object.freeze(["app-core"]),
  runAppTests: Object.freeze(["app-core"]),
  // src-tauri, and every crate it links or tests against. The job also runs
  // the process sampler's tests on macOS when the plan selects them, so every
  // sampler change selects it too.
  runDesktopChecks: Object.freeze(["desktop", "sampler"]),
  // The separately deployed relay and the shared protocol it routes.
  runRelayChecks: Object.freeze(["relay"]),
  // The wire format the desktop and the phone share, its client and the team
  // scenarios that speak it: one job on Linux, Windows and macOS.
  runSharedProtocolChecks: Object.freeze(["hub-client", "hub-protocol", "team-qa"]),
  // The phone's native crate (mobile/src-tauri) and every crate it links:
  // tested, linted and compiled for Android on Linux (#2156), and linked for
  // iOS on macOS, whose SDK only a Mac has. A change that builds for the
  // computer can still fail on mobile (#2101).
  runMobileRustChecks: Object.freeze(["mobile-rust"]),
  // The desktop app's Windows program, compiled on a Windows runner: the desktop
  // checks build src-tauri for macOS only, and code that compiles there can
  // still fail for Windows (#2163). It needs no Mac, so pull requests run it too.
  runWindowsChecks: Object.freeze(["desktop"]),
  // The process sampler's own tests and lints, which no build that links it
  // runs: on Linux, for pull requests too. Its macOS tests are a step of the
  // desktop checks, which run on a hosted Mac anyway.
  runSamplerChecks: Object.freeze(["sampler"]),
});
// The jobs above that use a hosted macOS runner. Their turn is asked for only
// when one of them is selected: a change that needs none would otherwise wait
// behind main and release runs for nothing (#1598).
export const HOSTED_MACOS_JOBS = Object.freeze([
  "runHmuxChecks",
  "runDesktopChecks",
  "runSharedProtocolChecks",
  "runMobileRustChecks",
]);
// The ones of them that also run on Linux, or on Linux and Windows. Without a
// turn they leave out only their macOS part.
export const PARTLY_MACOS_JOBS = Object.freeze(["runSharedProtocolChecks", "runMobileRustChecks"]);
// The ones whose code the linux-lints job checks on Linux.
export const LINUX_LINTED_JOBS = Object.freeze(["runHmuxChecks", "runDesktopChecks"]);
// The jobs whose tests take longer than a change should wait (#2866), with the suite
// each runs. A change waits for one only when the suite covers a file of it itself
// (suiteOwnsPath); any other change that selects the job runs it after the merge.
export const LONG_JOBS = Object.freeze({
  runAppTests: "app-core",
  runDesktopChecks: "desktop",
  runHmuxChecks: "hmux-core",
});
// The jobs of each long job in a run, by name. App core's tests have parts; its
// lints are a job of their own, and a short one.
export const LONG_JOB_NAMES = Object.freeze({
  runAppTests: /^App core checks \((?!lints\)).+\)$/,
  runDesktopChecks: /^Desktop checks$/,
  runHmuxChecks: /^Hmux checks$/,
});
// How old a pull request's green run may be for its merge queue entry to trust it.
// main moves meanwhile; what two changes break only together shows on main, in the
// run after the merge.
export const TRUSTED_RUN_HOURS = 6;
const PLAN_KEYS = Object.freeze([
  "runCodeChecks",
  ...Object.keys(RUST_JOB_SCOPES),
  "runMacosTurn",
  "macosInQueue",
  "runLinuxLints",
]);
// Every plan output: the job selections, then the commit the plan compared
// against (empty when it could not compare).
const PLAN_OUTPUT_KEYS = Object.freeze([...PLAN_KEYS, "comparisonBase"]);
const planOutputName = (key) => key.replace(/[A-Z]/g, (letter) => `_${letter.toLowerCase()}`);
// What a maintainer's pull request leaves to its merge queue entry and main: every
// job but the quick ones (runCodeChecks).
const LEFT_TO_THE_QUEUE = Object.freeze(PLAN_KEYS.filter((key) => key !== "runCodeChecks"));
// Each code job must succeed when its plan output selects it and be skipped
// otherwise.
const CODE_RESULTS = Object.freeze({
  STORE_STEPS_RESULT: "RUN_CODE_CHECKS",
  FRONTEND_TYPES_RESULT: "RUN_CODE_CHECKS",
  FRONTEND_RESULT: "RUN_CODE_CHECKS",
  SCRIPTS_VITEST_RESULT: "RUN_CODE_CHECKS",
  SCRIPTS_GROUPED_RESULT: "RUN_CODE_CHECKS",
  MOBILE_WEB_RESULT: "RUN_CODE_CHECKS",
  // Holds the hosted macOS jobs of a pull request, and those of a merge queue entry
  // while the release asks for a Mac first; on other events it does nothing.
  MACOS_TURN_RESULT: "RUN_MACOS_TURN",
  // Only says on the pull request's page where those jobs run.
  MACOS_IN_QUEUE_RESULT: "MACOS_IN_QUEUE",
  LINUX_LINTS_RESULT: "RUN_LINUX_LINTS",
  SHARED_PROTOCOL_RESULT: "RUN_SHARED_PROTOCOL_CHECKS",
  MOBILE_RUST_RESULT: "RUN_MOBILE_RUST_CHECKS",
  WINDOWS_RESULT: "RUN_WINDOWS_CHECKS",
  SAMPLER_RESULT: "RUN_SAMPLER_CHECKS",
  DEPENDENCY_ADVISORIES_RESULT: "RUN_CODE_CHECKS",
  HMUX_RESULT: "RUN_HMUX_CHECKS",
  HMUX_LINUX_RESULT: "RUN_HMUX_CHECKS",
  APP_LINTS_RESULT: "RUN_APP_CHECKS",
  APP_BUILD_RESULT: "RUN_APP_TESTS",
  APP_RESULT: "RUN_APP_TESTS",
  DESKTOP_RESULT: "RUN_DESKTOP_CHECKS",
  RELAY_RESULT: "RUN_RELAY_CHECKS",
});

const gitIn = (cwd, environment) => (args) =>
  execFileSync("git", args, {
    cwd,
    env: withoutLocalGitOverrides(environment),
    maxBuffer: 32 * 1024 * 1024,
    stdio: ["ignore", "pipe", "pipe"],
  });

function successfulRuns(listing) {
  const runs = listing?.workflow_runs;
  if (!Array.isArray(runs)) throw new Error("workflow run listing is incomplete");
  return runs.filter(
    (run) =>
      run?.status === "completed" && run.conclusion === "success" && COMMIT_SHA.test(run.head_sha ?? ""),
  );
}

/** Head commits of this workflow's successful push or dispatch runs on main. */
export function checkedMainCommits(listing) {
  return new Set(
    successfulRuns(listing)
      .filter((run) => run.head_branch === "main" && CHECKED_MAIN_EVENTS.includes(run.event))
      .map((run) => run.head_sha.toLowerCase()),
  );
}

/**
 * The commits main's merge queue checked successfully, each with the commit it
 * was put on top of. The run checked the change between the two, nothing below.
 */
export function checkedQueueEntries(listing) {
  return new Map(
    successfulRuns(listing)
      .filter((run) => run.event === "merge_group" && mergeQueueEntryBase(run.head_branch))
      .map((run) => [run.head_sha.toLowerCase(), mergeQueueEntryBase(run.head_branch)]),
  );
}

/**
 * Where a main run's range starts: the newest strict first-parent ancestor of
 * head with a successful push or dispatch run, moved up through the commits
 * above it that the merge queue checked on top of their parent (checked: true).
 * That can be head itself. Without such an ancestor in the searched window it is
 * the oldest commit searched (checked: false), and the run plans every check.
 * A run never starts from its own commit's push or dispatch run, so rerunning a
 * green run checks its code again instead of erasing its release evidence.
 */
export function findPushBase({
  head,
  checkedCommits,
  queueEntries = new Map(),
  cwd = process.cwd(),
  environment = process.env,
  depth = PUSH_BASE_SEARCH_DEPTH,
}) {
  if (!COMMIT_SHA.test(head ?? "")) throw new Error("push base lookup needs the full head commit");
  const history = gitIn(cwd, environment)([
    "rev-list",
    "--first-parent",
    `--max-count=${depth + 1}`,
    head,
  ])
    .toString()
    .trim()
    .split("\n");
  let at = history.findIndex((commit, index) => index > 0 && checkedCommits.has(commit));
  if (at === -1) return { base: history.slice(1).at(-1) ?? null, checked: false };
  while (at > 0 && queueEntries.get(history[at - 1]) === history[at]) at -= 1;
  return { base: history[at], checked: true };
}

/**
 * The commit of main's newest checked push or dispatch run: the newest strict
 * first-parent ancestor of head in checkedCommits, before findPushBase moves up
 * through the queue's checks. A failed or cancelled run never advances it, so
 * the range from it to head holds every commit no main run finished.
 */
export function lastCheckedMainRun({
  head,
  checkedCommits,
  cwd = process.cwd(),
  environment = process.env,
  depth = PUSH_BASE_SEARCH_DEPTH,
}) {
  if (!COMMIT_SHA.test(head ?? "")) throw new Error("push base lookup needs the full head commit");
  const history = gitIn(cwd, environment)(["rev-list", "--first-parent", `--max-count=${depth + 1}`, head])
    .toString()
    .trim()
    .split("\n");
  return history.find((commit, index) => index > 0 && checkedCommits.has(commit)) ?? null;
}

/**
 * Whether main's checks reached head (#2866): a successful push or dispatch run
 * on it, or, above main's newest such run below it, the merge queue's check of
 * every commit on top of its parent. A Beta starts on this; main's other runs
 * decide Stable.
 */
export function mainChecksReach({ head: given, checkedCommits, queueEntries, cwd, environment }) {
  const head = String(given ?? "").toLowerCase();
  if (checkedCommits.has(head)) return { reached: true, base: head, checked: true };
  const { base, checked } = findPushBase({ head, checkedCommits, queueEntries, cwd, environment });
  return { reached: checked && base === head, base, checked };
}

/**
 * Main's checked commits and the queue's checked entries, as findPushBase takes
 * them. After the merge only after-merge.yml's own runs count: the merge queue
 * checked no more than a change waits for, so its runs don't move that base.
 */
export function readCheckedMain({ repository, afterMerge = false }) {
  const workflowFile = afterMerge ? AFTER_MERGE_WORKFLOW_FILE : WORKFLOW_FILE;
  const runsOf = (event, branch) => listSuccessfulRuns({ repository, workflowFile, event, branch });
  return {
    checkedCommits: new Set(CHECKED_MAIN_EVENTS.flatMap((event) => [...checkedMainCommits(runsOf(event, "main"))])),
    queueEntries: afterMerge ? new Map() : checkedQueueEntries(runsOf("merge_group")),
  };
}

const listSuccessfulRuns = ({ repository, workflowFile, event, branch }) =>
  gitHubApi(
    `repos/${repository}/actions/workflows/${workflowFile}/runs` +
      `?event=${event}&status=success&per_page=${CHECKED_RUNS_PER_EVENT}${branch ? `&branch=${branch}` : ""}`,
  );

/**
 * What `look()` reads of the checks so far. When GitHub can't be read it looks
 * once more, and then counts nothing as checked: the run goes on and runs every
 * check, so the next base still has nothing unchecked below it.
 */
function checkedSoFar(look) {
  for (const again of [true, false]) {
    try {
      return look();
    } catch (error) {
      const then = again ? "looking once more" : "this run counts nothing as checked";
      console.log(`::warning::Could not read which commits were checked, so ${then}: ${error.message.split("\n")[0]}`);
    }
  }
  return { checkedCommits: new Set(), queueEntries: new Map() };
}

// A file's text without Dure's own version, which every release writes into the
// manifests and lockfiles of the parts above.
function withoutOwnVersion(path, text) {
  if (path.endsWith("/Cargo.lock")) return externalLockEntries(text);
  const file = VERSION_FILES.find((file) => file.path === path);
  return file ? replaceVersion(file, text, "0.0.0") : text;
}

export function planPublicCi({
  eventName,
  base,
  head,
  // Why somebody wants the macOS checks on this pull request (macosRequest).
  macosRequested = null,
  // The jobs whose cache main's copy no longer fits (lib/main-caches.mjs).
  staleMainCacheJobs = [],
  // Whether this run checks on main what no change waited for (after-merge.yml).
  afterMerge = false,
  // The long jobs that a merge queue entry's pull request passed in its own run
  // (pullRequestPasses).
  passedInPullRequest = [],
  // The ref the run is on, as GITHUB_REF names it.
  ref = "",
  // Whether a pull request is a maintainer's: from a branch of this repository, and
  // not opened by Dependabot.
  maintainerBranch = false,
  cwd = process.cwd(),
  environment = process.env,
}) {
  const runsAfterMerge = (key) => Object.hasOwn(LONG_JOBS, key) || key === "runSamplerChecks" || key === "runMacosTurn";
  // The long tests of main's commits, and of the release tags made from them, run there.
  const tag = /^refs\/tags\/(.+)$/.exec(ref)?.[1];
  const longTestsElsewhere = ref === "refs/heads/main" || (tag !== undefined && isReleaseTag(tag));
  const quick = eventName === "pull_request" && maintainerBranch && !macosRequested;
  // quickChecksOnly says that it left something out, which the run's page then explains.
  const leftToTheQueue = (plan) => quick && LEFT_TO_THE_QUEUE.some((key) => plan[key])
    ? { ...plan, ...Object.fromEntries(LEFT_TO_THE_QUEUE.map((key) => [key, false])), quickChecksOnly: true }
    : plan;
  const full = (reason) => leftToTheQueue({
    ...Object.fromEntries(
      PLAN_KEYS.map((key) => [key, afterMerge ? runsAfterMerge(key) : !(longTestsElsewhere && Object.hasOwn(LONG_JOBS, key))]),
    ),
    macosInQueue: false,
    comparisonBase: null,
    reason,
  });
  if (!COMPARED_EVENTS.includes(eventName)) {
    return full("manual-or-unsupported-event");
  }
  if (
    !COMMIT_SHA.test(base ?? "") ||
    !COMMIT_SHA.test(head ?? "") ||
    /^0+$/.test(base) ||
    /^0+$/.test(head)
  ) {
    return full("missing-comparison");
  }

  const git = gitIn(cwd, environment);
  try {
    if (git(["rev-parse", "HEAD"]).toString().trim() !== head.toLowerCase()) {
      return full("checkout-mismatch");
    }
    // PR and merge queue runs compare the event's base with the checked-out
    // merge commit. Push runs cover everything since the last checked main commit.
    git(["merge-base", "--is-ancestor", base, head]);
    const paths = parseNullDelimitedGitPaths(git(gitDiffNameOnlyArgs(base, head)));
    const scopes = classifyChangedPaths(paths);
    const checkedByQueue = base.toLowerCase() === head.toLowerCase();
    const rustJobs = Object.fromEntries(
      Object.entries(RUST_JOB_SCOPES).map(([job, consumed]) => [job, consumed.some((scope) => scopes.includes(scope))]),
    );
    rustJobs.runLinuxLints = LINUX_LINTED_JOBS.some((job) => rustJobs[job]);
    // Some caches are saved only by main's runs of a job: a push for which
    // main's copy of one no longer fits runs that job once more (#1598), before
    // or after the merge, where the job belongs.
    const refill = eventName === "push"
      ? staleMainCacheJobs.filter((job) => rustJobs[job] === false && runsAfterMerge(job) === afterMerge)
      : [];
    for (const job of refill) rustJobs[job] = true;
    const macosHere = macosRequested;
    if (afterMerge) {
      // The desktop job tests the sampler on macOS when the plan selects it.
      for (const job of Object.keys(rustJobs)) if (!runsAfterMerge(job)) rustJobs[job] = false;
    } else {
      const at = (commit, path) => withoutOwnVersion(path, git(["show", `${commit}:${path}`]).toString());
      const onlyItsVersion = (path) => {
        if (!path.endsWith("/Cargo.lock") && !VERSION_FILES.some((file) => file.path === path)) return false;
        try {
          return at(base, path) === at(head, path);
        } catch {
          // Added, removed, or not in the form a release writes.
          return false;
        }
      };
      const code = paths.filter((path) => !onlyItsVersion(path));
      for (const [job, suite] of Object.entries(LONG_JOBS)) {
        const asked = macosHere && HOSTED_MACOS_JOBS.includes(job);
        if (!asked && !code.some((path) => suiteOwnsPath(suite, path))) rustJobs[job] = false;
        // A merge queue entry doesn't run again what its pull request's own run
        // passed, unless it changes the part's own files on the sensitive ground (#2866).
        const sensitive = code.some((path) => onSensitiveGround(path) && suiteOwnsPath(suite, path));
        if (eventName === "merge_group" && passedInPullRequest.includes(job) && !sensitive) rustJobs[job] = false;
      }
    }
    const needsMacos = HOSTED_MACOS_JOBS.some((job) => rustJobs[job]);
    const macosInQueue = eventName === "pull_request" && needsMacos && !macosHere;
    if (macosInQueue) {
      for (const job of HOSTED_MACOS_JOBS) if (!PARTLY_MACOS_JOBS.includes(job)) rustJobs[job] = false;
    }
    return leftToTheQueue({
      runCodeChecks: !afterMerge && scopes.length > 0,
      ...rustJobs,
      runMacosTurn: needsMacos && !macosInQueue,
      macosInQueue,
      ...(eventName === "pull_request" && needsMacos && macosHere ? { macosHere } : {}),
      comparisonBase: base.toLowerCase(),
      reason: refill.length > 0 && (checkedByQueue || scopes.length === 0)
        ? "main-cache-refill"
        : checkedByQueue
        ? "checked-in-merge-queue"
        : scopes.length > 0
          ? "code-or-shared-inputs"
          : "documentation-only",
      changedPathCount: paths.length,
      scopes,
    });
  } catch {
    return full("comparison-unavailable");
  }
}

export function requirePublicCiSuccess(environment) {
  for (const key of ["PLAN_RESULT", "DOCUMENTATION_RESULT"]) {
    if (environment[key] !== "success") {
      throw new Error(`${key} must succeed; received ${environment[key] ?? "missing"}`);
    }
  }
  for (const plan of new Set(Object.values(CODE_RESULTS))) {
    if (!["true", "false"].includes(environment[plan])) {
      throw new Error(`${plan} must be an explicit true or false plan output`);
    }
  }
  for (const [key, plan] of Object.entries(CODE_RESULTS)) {
    const expected = environment[plan] === "true" ? "success" : "skipped";
    if (environment[key] !== expected) {
      throw new Error(`${key} must be ${expected}; received ${environment[key] ?? "missing"}`);
    }
  }
  // A run after the merge that gave way to a newer one is cancelled before this
  // result (#2866). One that reaches it all the same ran none of its hosted macOS jobs.
  if (environment.GIVE_WAY_RESULT !== "skipped") {
    throw new Error(`GIVE_WAY_RESULT must be skipped; received ${environment.GIVE_WAY_RESULT || "missing"}`);
  }
}

/**
 * The long jobs (keys of LONG_JOBS) that the pull request of the merge queue entry
 * on `branch` passed in its newest successful run on its current head, from the
 * last TRUSTED_RUN_HOURS, through `api(route)`, and why. When GitHub can't be read,
 * none counts as passed and every long job runs.
 */
export function pullRequestPasses({ api, repository, branch, now = Date.now() }) {
  const number = mergeQueueEntryPullRequest(branch);
  if (!number) return { jobs: [], reason: "This run is no merge queue entry, so every long job runs." };
  try {
    const head = api(`repos/${repository}/pulls/${number}`).head.sha;
    const runs = api(
      `repos/${repository}/actions/workflows/${WORKFLOW_FILE}/runs?event=pull_request&status=success&head_sha=${head}&per_page=20`,
    ).workflow_runs;
    const trusted = runs
      .filter((run) => run.head_sha === head && now - Date.parse(run.created_at) <= TRUSTED_RUN_HOURS * 3_600_000)
      .toSorted((a, b) => Date.parse(b.created_at) - Date.parse(a.created_at));
    if (trusted.length === 0) {
      return { jobs: [], reason: `Pull request #${number} has no successful run on ${head} from the last ${TRUSTED_RUN_HOURS} hours, so every long job runs.` };
    }
    const [run] = trusted;
    const jobs = latestRunJobs(api, repository, run.id);
    const passed = Object.entries(LONG_JOB_NAMES)
      .filter(([, name]) => {
        const own = jobs.filter((job) => name.test(job.name));
        return own.length > 0 && own.every((job) => job.conclusion === "success");
      })
      .map(([key]) => key);
    return { jobs: passed, reason: `The run ${run.html_url} of pull request #${number} passed ${passed.join(", ") || "no long job"}.` };
  } catch (error) {
    return { jobs: [], reason: `Could not read what the pull request's own run passed, so every long job runs: ${error.message}` };
  }
}

/** Whether a merge queue run stops before its jobs fan out, because GitHub replaced or
 * removed its entry and nothing waits for its result (#2866), and why. When GitHub
 * can't be read the run goes on: a look that couldn't be made has found nothing, and
 * merge-queue-cleanup.yml looks again. */
export function replacedEntry({ api, repository, entry }) {
  try {
    if (!entryReplaced({ api, repository, entry, branches: queueBranchCommits({ api, repository }) })) {
      return { stop: false, reason: "This entry is still in the merge queue, or already on main." };
    }
  } catch (error) {
    return { stop: false, reason: `Could not tell whether this entry is still in the merge queue, so its checks go on: ${error.message}` };
  }
  return {
    stop: true,
    reason: "GitHub replaced or removed this merge queue entry, so nothing waits for its checks, and they stop here. " +
      "A pull request that is still queued is checked by the run of its new entry.",
  };
}

/** What the page of a pull request that runs only the quick checks says about the others. */
export function quickChecksSummary() {
  return (
    "This pull request runs the quick checks only: documentation, store steps, types and lint, and the JavaScript suites.\n" +
    "Its Rust and macOS checks run in the merge queue, on the commit it puts on main.\n" +
    `To run them here as well, ${howToAskForMacosChecks({ fromFork: false, workflow: WORKFLOW_FILE })}.\n`
  );
}

function main() {
  const [command, ...extra] = process.argv.slice(2);
  if (extra.length > 0) throw new Error("Unexpected public CI arguments");
  if (command === "plan") {
    const plan = planPublicCi({
      eventName: process.env.CI_EVENT_NAME,
      base: process.env.CI_BASE_SHA,
      head: process.env.CI_HEAD_SHA,
      macosRequested: process.env.CI_MACOS_REQUEST || null,
      afterMerge: process.env.CI_TIER === AFTER_MERGE,
      ref: process.env.GITHUB_REF,
      staleMainCacheJobs: (process.env.CI_STALE_MAIN_CACHES ?? "").split(",").filter(Boolean),
      passedInPullRequest: (process.env.CI_PASSED_IN_PULL_REQUEST ?? "").split(",").filter(Boolean),
      maintainerBranch: process.env.CI_MAINTAINER_BRANCH === "true",
    });
    if (!process.env.GITHUB_OUTPUT) throw new Error("GITHUB_OUTPUT is required");
    if (plan.quickChecksOnly && process.env.GITHUB_STEP_SUMMARY) {
      appendFileSync(process.env.GITHUB_STEP_SUMMARY, quickChecksSummary());
    }
    appendFileSync(
      process.env.GITHUB_OUTPUT,
      PLAN_OUTPUT_KEYS.map((key) => `${planOutputName(key)}=${plan[key] ?? ""}\n`).join(""),
    );
    console.log(JSON.stringify(plan));
  } else if (command === "macos-request") {
    const { GITHUB_OUTPUT, GITHUB_REPOSITORY: repository, PULL_REQUEST: pullRequest } = process.env;
    if (!GITHUB_OUTPUT) throw new Error("GITHUB_OUTPUT is required");
    const request = macosRequest({ api: gitHubApi, repository, pullRequest });
    appendFileSync(GITHUB_OUTPUT, `reason=${(request ?? "").replaceAll(/\s+/g, " ")}\n`);
    console.log(request ? `This pull request runs its macOS checks itself: ${request}.` : "No label asks for the macOS checks here.");
  } else if (command === "macos-in-queue") {
    const { CI_FROM_FORK: fromFork, GITHUB_STEP_SUMMARY } = process.env;
    if (!GITHUB_STEP_SUMMARY) throw new Error("GITHUB_STEP_SUMMARY is required");
    const how = howToAskForMacosChecks({ fromFork: fromFork === "true", workflow: WORKFLOW_FILE });
    const message =
      "The macOS checks of this change run in the merge queue, on the commit it puts on main.\n" +
      `To run them on this pull request, ${how}.\n`;
    appendFileSync(GITHUB_STEP_SUMMARY, message);
    console.log(message.trim());
  } else if (command === "push-base") {
    if (!process.env.GITHUB_OUTPUT) throw new Error("GITHUB_OUTPUT is required");
    const head = process.env.CI_HEAD_SHA;
    const afterMerge = process.env.CI_TIER === AFTER_MERGE;
    const { checkedCommits, queueEntries } = checkedSoFar(() =>
      readCheckedMain({ repository: process.env.GITHUB_REPOSITORY, afterMerge }),
    );
    const { base, checked } = findPushBase({ head, checkedCommits, queueEntries });
    const lastRun = lastCheckedMainRun({ head, checkedCommits });
    appendFileSync(process.env.GITHUB_OUTPUT, `sha=${base ?? ""}\nchecked=${checked}\nlast-run=${lastRun ?? ""}\n`);
    console.log(JSON.stringify({ head, base, checked, lastRun }));
  } else if (command === "main-caches") {
    // Only an optimization: when it can't tell, every job stays as planned.
    if (!process.env.GITHUB_OUTPUT) throw new Error("GITHUB_OUTPUT is required");
    let stale = [];
    try {
      const caches = readMainCaches({
        cwd: process.cwd(),
        head: process.env.CI_HEAD_SHA,
        lastRun: process.env.CI_LAST_RUN_SHA || null,
        repository: process.env.GITHUB_REPOSITORY,
        api: gitHubApi,
      });
      stale = caches.filter((cache) => cache.stale).map((cache) => cache.job);
      for (const cache of caches.filter((cache) => cache.error))
        console.log(`Could not tell whether main's ${cache.name} cache is current: ${cache.error}`);
      console.log(JSON.stringify(caches));
    } catch (error) {
      console.log(`Could not tell whether main's caches are current: ${error.message}`);
    }
    appendFileSync(process.env.GITHUB_OUTPUT, `stale=${[...new Set(stale)].join(",")}\n`);
  } else if (command === "trim-caches") {
    const { GITHUB_REPOSITORY: repository, GITHUB_STEP_SUMMARY } = process.env;
    if (!repository) throw new Error("GITHUB_REPOSITORY is required");
    const remove = (id) =>
      execFileSync("gh", ["api", "--method", "DELETE", `repos/${repository}/actions/caches/${id}`], { stdio: ["ignore", "ignore", "pipe"] });
    // A copy that stays only takes room, and the next queue entry tries again.
    try {
      const { summary, failures } = removeReplacedCopies({ api: gitHubApi, remove, repository });
      console.log(summary);
      if (GITHUB_STEP_SUMMARY) appendFileSync(GITHUB_STEP_SUMMARY, summary);
      if (failures > 0) console.log(`::warning::${failures} replaced copies of main's caches could not be removed.`);
    } catch (error) {
      console.log(`::warning::Could not look for replaced copies of main's caches: ${error.message}`);
    }
  } else if (command === "cache-keys") {
    // The hashes that the keys of the caches only main keeps end in.
    if (!process.env.GITHUB_OUTPUT) throw new Error("GITHUB_OUTPUT is required");
    const hashes = cacheHashes({ cwd: process.cwd() });
    appendFileSync(process.env.GITHUB_OUTPUT, Object.entries(hashes).map(([name, hash]) => `${name}=${hash}\n`).join(""));
    console.log(JSON.stringify(hashes));
  } else if (command === "pull-request-passes") {
    if (!process.env.GITHUB_OUTPUT) throw new Error("GITHUB_OUTPUT is required");
    const branch = (process.env.GITHUB_REF ?? "").replace(/^refs\/heads\//, "");
    const { jobs, reason } = pullRequestPasses({ api: gitHubApi, repository: process.env.GITHUB_REPOSITORY, branch });
    appendFileSync(process.env.GITHUB_OUTPUT, `jobs=${jobs.join(",")}\n`);
    console.log(reason);
  } else if (command === "replaced") {
    const { GITHUB_REPOSITORY: repository, CI_HEAD_SHA: entry } = process.env;
    if (!repository || !entry) throw new Error("GITHUB_REPOSITORY and CI_HEAD_SHA are required");
    const { stop, reason } = replacedEntry({ api: gitHubApi, repository, entry });
    console.log(stop ? `::error::${reason}` : reason);
    if (stop) process.exitCode = 1;
  } else if (command === "check") {
    requirePublicCiSuccess(process.env);
    console.log("Every selected public repository check succeeded.");
  } else {
    throw new Error("Usage: node scripts/public-ci.mjs <macos-request|macos-in-queue|plan|push-base|main-caches|trim-caches|cache-keys|pull-request-passes|replaced|check>");
  }
}

if (import.meta.main) {
  try {
    main();
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    process.exitCode = 1;
  }
}
