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

// Root pins, release configuration and entitlements that a release reads or
// applies from the workflow checkout alongside Cargo's configuration (the
// source is checked out below the workflow checkout, and Cargo reads `.cargo/`
// from every folder above it).
export const RELEASE_TOOLING_PINS = Object.freeze([
  ".node-version",
  "Cargo.lock",
  "Cargo.toml",
  "package.json",
  "pnpm-lock.yaml",
  "pnpm-workspace.yaml",
  "rust-toolchain.toml",
  "src-tauri/macos-release.entitlements",
  "src-tauri/tauri.beta.conf.json",
]);

// Exact closure of the release workflows (release.yml and the workflows it
// calls), the scripts and shell helpers they execute, and the modules/native
// files those scripts load. `scripts/release-gate.test.mjs` enforces exact
// bidirectional parity so additions fail closed and unrelated QA/dev scripts
// or non-release workflows never stall Beta releases (#2866).
export const RELEASE_TOOLING_WORKFLOW_FILES = Object.freeze([
  ".github/workflows/hosted-macos-turn.yml",
  ".github/workflows/linux-desktop-build.yml",
  ".github/workflows/release-launch-check.yml",
  ".github/workflows/release.yml",
  "cli/lib/agent-registry-file.mjs",
  "cli/lib/deb-archive.mjs",
  "cli/lib/fd-verified-read.mjs",
  "cli/lib/older-readers.mjs",
  "cli/lib/owner-file.mjs",
  "cli/lib/package-version.mjs",
  "crates/dure-app/control-plane/tests/fixtures/fake-claude-agent-sdk-cli.mjs",
  "scripts/assemble-macos-shared-app.mjs",
  "scripts/build-latest-json.mjs",
  "scripts/bundle-release-dmg.mjs",
  "scripts/check-macos-provisioning.mjs",
  "scripts/check-macos-signing.mjs",
  "scripts/ci-apt-update.sh",
  "scripts/ci-prepare-pnpm.mjs",
  "scripts/ensure-ghostty-vt-proof.mjs",
  "scripts/entitle-macos-release.mjs",
  "scripts/host-tools.mjs",
  "scripts/hosted-macos-turn.mjs",
  "scripts/lib/app-executable.mjs",
  "scripts/lib/atomic-directory-move.mjs",
  "scripts/lib/backend-runtime-fingerprint.mjs",
  "scripts/lib/background-cpu-priority.mjs",
  "scripts/lib/build-storage-admission.mjs",
  "scripts/lib/build-storage-diagnostics.mjs",
  "scripts/lib/build-storage-host.mjs",
  "scripts/lib/build-storage-reservation.mjs",
  "scripts/lib/ci-queue-wait.mjs",
  "scripts/lib/daily-driver.mjs",
  "scripts/lib/dev-node-tool.mjs",
  "scripts/lib/disk-gc-scope.mjs",
  "scripts/lib/disk-reclaim.mjs",
  "scripts/lib/disk-space.mjs",
  "scripts/lib/durable-file.mjs",
  "scripts/lib/dure-home.mjs",
  "scripts/lib/foreground-priority-guard.mjs",
  "scripts/lib/git-environment.mjs",
  "scripts/lib/git-integration.mjs",
  "scripts/lib/github-api.mjs",
  "scripts/lib/github-labels.mjs",
  "scripts/lib/gzip-tar.mjs",
  "scripts/lib/hmux-test-only-path.mjs",
  "scripts/lib/host-resource-admission.mjs",
  "scripts/lib/host-tools.mjs",
  "scripts/lib/hosted-macos-line.mjs",
  "scripts/lib/linux-manifest-artifacts.mjs",
  "scripts/lib/linux-package-files.mjs",
  "scripts/lib/macos-dictation-helper.mjs",
  "scripts/lib/macos-distribution-verification.mjs",
  "scripts/lib/macos-executable-signing.mjs",
  "scripts/lib/macos-keychain-probe.mjs",
  "scripts/lib/macos-notarization.mjs",
  "scripts/lib/macos-provisioning.mjs",
  "scripts/lib/macos-session-starter.mjs",
  "scripts/lib/macos-signing-readiness.mjs",
  "scripts/lib/macos-updater-archive.mjs",
  "scripts/lib/main-caches.mjs",
  "scripts/lib/main-merge-queue.mjs",
  "scripts/lib/native-build-slot.mjs",
  "scripts/lib/owner-only-state.mjs",
  "scripts/lib/package-manifest-script-impact.mjs",
  "scripts/lib/packaged-node.mjs",
  "scripts/lib/process-identity.mjs",
  "scripts/lib/public-release-contract.mjs",
  "scripts/lib/pull-request-macos-checks.mjs",
  "scripts/lib/push-gate-scope.mjs",
  "scripts/lib/release-bundle-contract.mjs",
  "scripts/lib/release-candidate.mjs",
  "scripts/lib/release-cargo-workspaces.json",
  "scripts/lib/release-dmg-settings.mjs",
  "scripts/lib/release-download.mjs",
  "scripts/lib/release-feed.mjs",
  "scripts/lib/release-gate.mjs",
  "scripts/lib/release-host-admission.mjs",
  "scripts/lib/release-notes.mjs",
  "scripts/lib/release-push.mjs",
  "scripts/lib/release-source-checks.mjs",
  "scripts/lib/release-tag-key.mjs",
  "scripts/lib/release-version-floor.mjs",
  "scripts/lib/release-version.mjs",
  "scripts/lib/run-artifact.mjs",
  "scripts/lib/script-test-graph-paths.mjs",
  "scripts/lib/startable-command.mjs",
  "scripts/lib/warm-build-output.mjs",
  "scripts/lib/whats-new.mjs",
  "scripts/lib/windows-private-storage.mjs",
  "scripts/lib/windows-process-identity.mjs",
  "scripts/lib/worktree-inventory.mjs",
  "scripts/linux-desktop-supply.mjs",
  "scripts/linux-release-packages.mjs",
  "scripts/macos-release-assembly.mjs",
  "scripts/manage-ci-cargo-target.sh",
  "scripts/manage-hosted-signing-keychain.sh",
  "scripts/native/atomic-directory-move.py",
  "scripts/native/keychain-access-probe.c",
  "scripts/native/keychain-access-probe.m",
  "scripts/native/linux-process-boundary.py",
  "scripts/native/native-build-slot.py",
  "scripts/native/owned-process-observer.c",
  "scripts/native/windows-private-storage.ps1",
  "scripts/native/windows-process-boundary.js",
  "scripts/prepare-ci-cargo-home.sh",
  "scripts/prepare-release-candidate.mjs",
  "scripts/public-ci.mjs",
  "scripts/qa/fake-provider/claude",
  "scripts/qa/fake-provider/dure-qa-fake-provider-common.sh",
  "scripts/qa/lib/macos-release-session-eval.mjs",
  "scripts/qa/linux-package-smoke.sh",
  "scripts/qa/macos-package-smoke.sh",
  "scripts/qa/macos-process-windows.swift",
  "scripts/qa/macos-release-launch-check.sh",
  "scripts/qa/macos-release-session-check.mjs",
  "scripts/release-dependencies.mjs",
  "scripts/release-public.mjs",
  "scripts/release-queue-wait.mjs",
  "scripts/remote-git-checkout-helper-artifact.mjs",
  "scripts/require-macos-launch-enforcement.mjs",
  "scripts/run-with-build-storage.mjs",
  "scripts/run-with-foreground-priority.mjs",
  "scripts/stage-mobile-runtime.mjs",
  "scripts/validate-release-assets.mjs",
  "scripts/verify-release-state.mjs",
]);

const RELEASE_TOOLING_FILES = new Set([
  ...RELEASE_TOOLING_PINS,
  ...RELEASE_TOOLING_WORKFLOW_FILES,
]);

/**
 * Whether a repository file is release tooling: what a Beta's workflow commit
 * runs or configures, which its source's check covers while the file is the
 * same in both.
 */
export function isReleaseTooling(path) {
  return RELEASE_TOOLING_FILES.has(path) || path.startsWith(".cargo/");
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
  // hears why each commit above it was passed over. `released(sha)` names the
  // release that already has a commit: the walk ends there, as neither it nor
  // a commit below it brings anything new (v0.3.127 rebuilt v0.3.126's source).
  function newestBetaSource(history, { since = () => undefined, log = () => {}, released = () => undefined } = {}) {
    let newest;
    for (const sha of history) {
      const release = released(sha);
      if (release)
        throw new Error(
          `release_beta_source_required: ${release} already has ${sha}, the newest commit a Beta could build; ` +
            `nothing above it on main has the check a Beta needs yet; ${newest ?? "main has nothing after it"}`,
        );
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
