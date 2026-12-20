import { mergeQueueEntryBase } from "./main-merge-queue.mjs";

const FULL_COMMIT_SHA = /^[0-9a-f]{40}$/i;

export function normalizeFullCommitSha(value, label = "commit SHA") {
  if (typeof value !== "string" || !FULL_COMMIT_SHA.test(value)) {
    throw new Error(`${label} must be a full 40-character commit SHA`);
  }
  return value.toLowerCase();
}

// Only a run that checked the commit itself is evidence: a push (main only) or
// a manual dispatch, which runs every check on its exact commit, on main or on
// another same-repository ref such as the release tag. A pull request run at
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
  return [...exact, ...queueCheckRuns(base, runs)];
}

/** The merge queue's successful runs of the commit it put on main. */
export function queueCheckRuns(base, runs) {
  return successfulRunsAt(base, runs).filter(
    (run) => run.event === "merge_group" && mergeQueueEntryBase(run.headBranch) !== null,
  );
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

function namedJobs(listing) {
  const jobs = listing?.jobs;
  if (!Array.isArray(jobs) || jobs.length !== listing.total_count) return null;
  return jobs.filter((job) => typeof job?.name === "string");
}

function requiredJobGaps(named) {
  const required = named.filter((job) => job.name === RELEASE_CI_REQUIRED_JOB);
  return required.length === 1
    ? conclusionGaps(required[0])
    : [`${RELEASE_CI_REQUIRED_JOB} ${required.length === 0 ? "missing" : "ambiguous"}`];
}

/**
 * Why a merge queue run's latest-attempt job listing is not the queue's check
 * of the change it put on main; [] if it is. Its plan chose the checks for that
 * change, the long tests of sensitive ground among them, and the required
 * result says they passed. A documentation change runs no code suite.
 */
export function queueCheckGaps(listing) {
  const named = namedJobs(listing);
  return named ? requiredJobGaps(named) : ["job listing incomplete"];
}

/** Why a run's latest-attempt job listing is not release evidence; [] if it is. */
export function ciEvidenceGaps(listing) {
  const named = namedJobs(listing);
  if (!named) return ["job listing incomplete"];
  const gaps = requiredJobGaps(named);
  for (const prefix of RELEASE_CI_EVIDENCE_JOB_PREFIXES) {
    // Every job of the suite must have run and succeeded; none may be skipped.
    const suite = named.filter((job) => job.name.startsWith(prefix));
    gaps.push(...(suite.length === 0 ? [`${prefix} missing`] : suite.flatMap(conclusionGaps)));
  }
  return gaps;
}

/**
 * Why a Beta can't ship the commits it adds to the version it follows; [] if
 * it can (#2866). `commits` runs newest first. Each needs the merge queue's
 * check of its change (`queueGaps`), unless a run with every suite on that
 * commit (`fullGaps`) found it and everything below it checked: then the walk
 * stops there. Both return [] for evidence, else why not.
 */
export function betaRangeGaps(commits, { fullGaps, queueGaps }) {
  const gaps = [];
  for (const sha of commits) {
    const full = fullGaps(sha);
    if (full.length === 0) break;
    const queue = queueGaps(sha);
    if (queue.length > 0) gaps.push(`${sha.slice(0, 10)}: ${[...queue, ...full].join(", ")}`);
  }
  return gaps;
}

const BETA_CI_ADVICE =
  "a Beta needs the merge queue's successful check of every change since the version it follows, " +
  "or main's run with every suite on a later commit; for a change put on main outside the queue, " +
  "wait for main's run on it to succeed";

/**
 * The public CI a release's commits need, read through `gh` (the CLI) and
 * `api` (a REST route reader) once per command. Each check throws a
 * `release_…_required` error that says what is missing.
 */
export function releaseCiEvidence({ gh, api, repository }) {
  const runsRead = new Map();
  const jobsRead = new Map();
  const runsAt = (sha) => {
    if (!runsRead.has(sha)) {
      runsRead.set(sha, JSON.parse(gh(
        "run", "list", "--repo", repository, "--commit", sha,
        "--workflow", "public-repository.yml", "--limit", "30",
        "--json", "headSha,status,conclusion,databaseId,event,headBranch",
      )));
    }
    return runsRead.get(sha);
  };
  const jobsOf = (run) => {
    if (!Number.isSafeInteger(run.databaseId) || run.databaseId <= 0) {
      throw new Error("release_exact_ci_run_id_invalid");
    }
    if (!jobsRead.has(run.databaseId)) {
      jobsRead.set(run.databaseId, api(`repos/${repository}/actions/runs/${run.databaseId}/jobs?filter=latest&per_page=100`));
    }
    return jobsRead.get(run.databaseId);
  };
  // [] when one of `runs` passes `gapsOf`, else what each of them lacks.
  const runGaps = (runs, gapsOf, label, none) => {
    const observed = [];
    for (const candidate of runs) {
      const gaps = gapsOf(jobsOf(candidate));
      if (gaps.length === 0) return [];
      observed.push(`${label} ${candidate.databaseId}: ${gaps.join(", ")}`);
    }
    return observed.length > 0 ? observed : [none];
  };
  // Any of these runs may carry the evidence; one can conclude success with its
  // code jobs skipped, as a documentation-only push run does.
  const fullGaps = (sha) => runGaps(exactCiEvidenceRuns(sha, runsAt(sha)), ciEvidenceGaps, "run", "no successful run");
  const queueGaps = (sha) =>
    runGaps(queueCheckRuns(sha, runsAt(sha)), queueCheckGaps, "queue run", "no successful queue run");

  function exactCi(sha) {
    const gaps = fullGaps(sha);
    if (gaps.length === 0) return;
    throw new Error(
      `release_exact_ci_required: ${sha} (${gaps.join("; ")}); ` +
        "run public-repository.yml on a ref at this commit and wait for it to succeed, " +
        `for example \`gh workflow run public-repository.yml --repo ${repository} --ref main\` ` +
        "while main points at it",
    );
  }

  // The commit of a Beta itself: the queue's check of its change, or a run with
  // every suite on it.
  function betaCommitCi(sha) {
    const full = fullGaps(sha);
    if (full.length === 0) return;
    const queue = queueGaps(sha);
    if (queue.length === 0) return;
    throw new Error(`release_beta_ci_required: ${sha} (${[...queue, ...full].join("; ")}); ${BETA_CI_ADVICE}`);
  }

  // A Beta waits for the checks the merge queue ran on each change it adds to
  // the version it follows (`since`, a tag), the long tests of sensitive ground
  // among them, not for main's run of every suite: those decide Stable (#2865,
  // #2866). Beyond the 100 commits one comparison lists, it needs main's run as
  // a full version does.
  function betaCi(sha, since) {
    const comparison = api(`repos/${repository}/compare/${since}...${sha}?per_page=100`);
    const commits = Array.isArray(comparison?.commits) ? comparison.commits : [];
    if (commits.length === 0 || commits.length !== comparison.total_commits) return exactCi(sha);
    const newestFirst = commits.map((commit) => normalizeFullCommitSha(commit?.sha, "compared commit")).reverse();
    if (newestFirst[0] !== sha) return exactCi(sha);
    const gaps = betaRangeGaps(newestFirst, { fullGaps, queueGaps });
    if (gaps.length === 0) return;
    throw new Error(`release_beta_ci_required: ${sha} since ${since} (${gaps.join("; ")}); ${BETA_CI_ADVICE}`);
  }

  // The CI a staged or published version's commits need. A Beta's tag commit
  // differs from its source only in the version files, which checkVersionCommit
  // has just proved, so its own run is not waited for: it decides Stable.
  function releaseCommitsCi({ sourceSha, workflowSha, tagSha, verification }) {
    if (verification !== "beta") {
      for (const sha of new Set([sourceSha, workflowSha, tagSha])) exactCi(sha);
      return;
    }
    for (const sha of new Set([sourceSha, workflowSha])) betaCommitCi(sha);
  }

  return { exactCi, betaCi, releaseCommitsCi };
}
