import { mergeQueueEntryBase } from "./main-merge-queue.mjs";

const FULL_COMMIT_SHA = /^[0-9a-f]{40}$/i;

export function normalizeFullCommitSha(value, label = "commit SHA") {
  if (typeof value !== "string" || !FULL_COMMIT_SHA.test(value)) {
    throw new Error(`${label} must be a full 40-character commit SHA`);
  }
  return value.toLowerCase();
}

// Only a run that checked the commit itself is evidence: a push (main only) or
// a manual dispatch, which runs every check on its exact commit. On main and on a
// release's tag both leave out the long tests, which after-merge.yml runs on main
// and no release waits for (#2866). A pull request run at
// the same SHA checked a merge commit, planned from the pull request's base
// instead of the last checked main commit.
const EVIDENCE_EVENTS = new Set(["push", "workflow_dispatch"]);

function successfulRunsAt(baseInput, runs) {
  const base = normalizeFullCommitSha(baseInput, "release base");
  if (!Array.isArray(runs)) {
    throw new Error("CI run response must be an array");
  }
  return runs.filter(
    (run) =>
      typeof run?.headSha === "string" &&
      run.headSha.toLowerCase() === base &&
      run.status === "completed" &&
      run.conclusion === "success",
  );
}

export function exactSuccessfulCiRuns(base, runs) {
  return successfulRunsAt(base, runs).filter((run) => EVIDENCE_EVENTS.has(run.event));
}

/**
 * The runs that may hold the evidence for a commit: those above, then the merge
 * queue's runs of the commit it put on main. A queue run checked one change on
 * top of the entry ahead and says nothing about what lies below, so it counts
 * only beside a run from above: main's push run skips the suites, and succeeds,
 * once it found everything up to the commit checked.
 */
export function exactCiEvidenceRuns(base, runs) {
  const exact = exactSuccessfulCiRuns(base, runs);
  if (exact.length === 0) return [];
  const queued = successfulRunsAt(base, runs).filter(
    (run) => run.event === "merge_group" && mergeQueueEntryBase(run.headBranch) !== null,
  );
  return [...exact, ...queued];
}

// A public-repository.yml run also concludes success when its plan skipped
// every code suite, as for a documentation-only push. Release evidence needs
// the required result and the code suites to have actually run and passed.
export const RELEASE_CI_REQUIRED_JOB = "Public repository checks";
// The frontend and script suites run as matrix jobs whose names carry a
// suffix for their part, such as "Frontend checks (shard 1)".
export const RELEASE_CI_EVIDENCE_JOB_PREFIXES = Object.freeze([
  "Frontend checks",
  "Script checks",
]);

function conclusionGaps(job) {
  return job.conclusion === "success" ? [] : [`${job.name} ${job.conclusion || "unfinished"}`];
}

/** Why a run's latest-attempt job listing is not release evidence; [] if it is. */
export function ciEvidenceGaps(listing) {
  const jobs = listing?.jobs;
  if (!Array.isArray(jobs) || jobs.length !== listing.total_count) {
    return ["job listing incomplete"];
  }
  const named = jobs.filter((job) => typeof job?.name === "string");
  const required = named.filter((job) => job.name === RELEASE_CI_REQUIRED_JOB);
  const gaps =
    required.length === 1
      ? conclusionGaps(required[0])
      : [`${RELEASE_CI_REQUIRED_JOB} ${required.length === 0 ? "missing" : "ambiguous"}`];
  for (const prefix of RELEASE_CI_EVIDENCE_JOB_PREFIXES) {
    // Every job of the suite must have run and succeeded; none may be skipped.
    const suite = named.filter((job) => job.name.startsWith(prefix));
    gaps.push(...(suite.length === 0 ? [`${prefix} missing`] : suite.flatMap(conclusionGaps)));
  }
  return gaps;
}
