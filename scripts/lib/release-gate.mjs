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

// Files a release runs from its workflow commit, or that set how they run,
// besides every workflow, every script but tests and their data, and Cargo's
// configuration (the source is checked out below the workflow checkout, and
// Cargo reads the configuration of every folder above it): the toolchain and
// package pins, what the launch check reads from the workflow checkout, and
// what the release workflows' scripts import from outside scripts/
// (release-gate.test.mjs keeps that list whole).
const RELEASE_TOOLING_FILES = new Set([
  ".node-version",
  "Cargo.lock",
  "Cargo.toml",
  "package.json",
  "pnpm-lock.yaml",
  "pnpm-workspace.yaml",
  "rust-toolchain.toml",
  "src-tauri/macos-release.entitlements",
  "src-tauri/tauri.beta.conf.json",
  "cli/lib/agent-registry-file.mjs",
  "cli/lib/deb-archive.mjs",
  "cli/lib/fd-verified-read.mjs",
  "cli/lib/older-readers.mjs",
  "cli/lib/owner-file.mjs",
  "cli/lib/package-version.mjs",
]);

/**
 * Whether a repository file is release tooling: what a Beta's workflow commit
 * runs, which its source's check covers while the file is the same in both.
 * Every script counts, not only the ones a workflow names: shell scripts and
 * the programs scripts start are no imports a scan could follow.
 */
export function isReleaseTooling(path) {
  if (RELEASE_TOOLING_FILES.has(path) || path.startsWith(".github/") || path.startsWith(".cargo/")) return true;
  return path.startsWith("scripts/") && !isTestOrTestData(path);
}

/**
 * What lives under scripts/ but no release job runs or reads: tests, the
 * fixtures tests and QA runs load, and the baseline the architecture check
 * compares with (a release's checks read the source's copy).
 * release-gate.test.mjs looks through what the release workflows run for a
 * name of one, which only the files that sort paths may have.
 */
function isTestOrTestData(path) {
  return /\.test\.[cm]?[jt]sx?$/.test(path)
    || /\/fixtures\//.test(path)
    || /\.fixture\.[^/]+$/.test(path)
    || path === "scripts/architecture-fitness-baseline.json";
}

/**
 * The public CI a release's commits need, read through `gh` (the CLI) and
 * `api` (a REST route reader). `checksReach(sha)` says whether main's checks
 * reached a commit, as public-ci.mjs's mainChecksReach does,
 * `checkFilesChanged(since, sha)` which files that decide the checks changed
 * between a release tag and a commit, and `toolingFilesChanged(from, to)`
 * which release tooling files differ between two commits (both null when they
 * can't tell). Each check throws a `release_…_required` error that says what
 * is missing.
 */
export function releaseCiEvidence({ gh, api, repository, checksReach, checkFilesChanged, toolingFilesChanged }) {
  function exactCi(sha) {
    const runs = JSON.parse(gh(
      "run", "list", "--repo", repository, "--commit", sha,
      "--workflow", "public-repository.yml", "--limit", "30",
      "--json", "headSha,status,conclusion,databaseId,event,headBranch",
    ));
    // Any of these runs may carry the evidence; one can conclude success with its
    // code jobs skipped, as a documentation-only push run does.
    const observed = [];
    for (const candidate of exactCiEvidenceRuns(sha, runs)) {
      if (!Number.isSafeInteger(candidate.databaseId) || candidate.databaseId <= 0) {
        throw new Error("release_exact_ci_run_id_invalid");
      }
      const gaps = ciEvidenceGaps(
        api(`repos/${repository}/actions/runs/${candidate.databaseId}/jobs?filter=latest&per_page=100`),
      );
      if (gaps.length === 0) return;
      observed.push(`run ${candidate.databaseId}: ${gaps.join(", ")}`);
    }
    throw new Error(
      `release_exact_ci_required: ${sha} (${observed.join("; ") || "no successful run"}); ` +
        "run public-repository.yml on a ref at this commit and wait for it to succeed, " +
        `for example \`gh workflow run public-repository.yml --repo ${repository} --ref main\` ` +
        "while main points at it",
    );
  }

  // A Beta waits for the checks of what each change touched, the long tests of
  // sensitive ground among them, as main's runs and the merge queue ran them,
  // not for a run of every suite on its own commit: that decides Stable (#2865,
  // #2866). A change to the checks themselves since the version the Beta
  // follows (`since`, its tag) is judged by a run of every suite on the Beta's
  // commit, as a full version's is, not by its own queue run.
  function betaCi(sha, { since } = {}) {
    if (since) {
      const changed = checkFilesChanged(since, sha);
      if (changed === null || changed.length > 0) {
        try {
          return exactCi(sha);
        } catch (error) {
          const why = changed === null ? `what changed since ${since} is unreadable` : `the checks changed since ${since}: ${changed.join(", ")}`;
          throw new Error(`release_beta_ci_required: ${sha} (${why}); ${error.message}`);
        }
      }
    }
    const { reached, base, checked } = checksReach(sha);
    if (reached) return;
    // A commit main's checks don't reach, as on another branch, can still
    // have the evidence a full version needs.
    try {
      return exactCi(sha);
    } catch (error) {
      throw new Error(
        `release_beta_ci_required: ${sha} (${checked ? `main's checks reach ${base}` : "no successful run of main within reach"}); ` +
          "a Beta needs main's successful run on its commit, or the merge queue's successful check of every commit " +
          "above main's newest successful run; for a commit put on main outside the queue, wait for main's run on it " +
          `or on a later commit to succeed; ${error.message}`,
      );
    }
  }

  // The CI a staged or published version's commits need. A Beta's source
  // passed betaCi, and its workflow commit betaWorkflowCi, in the release run's
  // source job, which
  // publication requires to have succeeded; the lists of recent runs it read
  // reach back about a day, so it is not repeated. Its tag commit differs from
  // its source only in the version files, which checkVersionCommit has just
  // proved, so its own run is not waited for: it decides Stable.
  function releaseCommitsCi({ sourceSha, workflowSha, tagSha, verification }) {
    if (verification === "beta") return;
    for (const sha of new Set([sourceSha, workflowSha, tagSha])) exactCi(sha);
  }

  // The commit a Beta of main builds (#2866): the newest of `history`, main's
  // first-parent commits newest first, that betaCi admits, each against the
  // tag `since(sha)` names. A Beta never waits for a commit that isn't checked
  // yet, or whose check failed: it builds the one below it that is. `log`
  // hears why each commit above it was passed over.
  function newestBetaSource(history, { since = () => undefined, log = () => {} } = {}) {
    let newest;
    for (const sha of history) {
      try {
        betaCi(sha, { since: since(sha) });
        return sha;
      } catch (error) {
        // betaCi's refusal moves on, also when one commit's runs couldn't be
        // read: the Beta then builds an older checked commit, never an
        // unchecked one. A failure to read main's checked commits stops.
        if (!String(error?.message).startsWith("release_beta_ci_required")) throw error;
        log(`Not building ${sha}: ${error.message}`);
        newest ??= error.message;
      }
    }
    throw new Error(
      `release_beta_source_required: none of main's newest ${history.length} commits has the check a Beta needs; ${newest}`,
    );
  }

  // A Beta's workflow commit, main's head at dispatch, runs the release's
  // tooling. While no tooling file differs from its source's, the source's
  // check covers it; otherwise it needs a check of its own, as the source does.
  function betaWorkflowCi(workflowSha, sourceSha, { since } = {}) {
    if (workflowSha === sourceSha) return;
    const changed = toolingFilesChanged(sourceSha, workflowSha);
    if (changed !== null && changed.length === 0) return;
    try {
      betaCi(workflowSha, { since });
    } catch (error) {
      const why = changed === null
        ? `what differs from ${sourceSha} is unreadable`
        : `the release tooling differs from ${sourceSha}: ${changed.join(", ")}`;
      throw new Error(`release_beta_workflow_ci_required: ${workflowSha} (${why}); ${error.message}`);
    }
  }

  return { exactCi, betaCi, betaWorkflowCi, newestBetaSource, releaseCommitsCi };
}
