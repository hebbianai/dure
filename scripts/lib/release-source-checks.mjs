// The checks a release's source and workflow commit need, with what they read
// from the release's own checkout: which files changed since the version a
// Beta follows, which release tooling differs between two commits, and main's
// history below the workflow commit, where a Beta looks for its source (#2866).
import { decidesChecks, parseNullDelimitedGitPaths } from "./push-gate-scope.mjs";
import { isReleaseTooling, releaseCiEvidence } from "./release-gate.mjs";
import { mainChecksReach, readCheckedMain } from "../public-ci.mjs";

// How far below main's head a Beta looks for a checked commit to build.
export const BETA_SOURCE_DEPTH = 30;

/**
 * releaseCiEvidence's checks for `repository`, read through `gh` and `api` as
 * it takes them, `git(...args)` (git's trimmed output) and `run(program, args)`
 * (a program's output), both of which throw when the program fails. Besides
 * those checks it gives `firstParents(sha, depth)`, a commit and those below
 * it along first parents, newest first and at most `depth` when given, and
 * `sourceCi`, the checks of one release's source and workflow commit.
 */
export function releaseSourceChecks({ gh, api, git, run, repository }) {
  // Main's checked commits, read once, for a Beta's commits.
  let checkedMain;
  const evidence = releaseCiEvidence({
    gh,
    api,
    repository,
    checksReach: (head) => mainChecksReach({ head, ...(checkedMain ??= readCheckedMain({ repository })) }),
    // The tag as this checkout has it, never a branch of the same name.
    checkFilesChanged: (since, head) => {
      let tag;
      try {
        tag = git("rev-parse", "--verify", "--quiet", `refs/tags/${since}^{commit}`);
      } catch {
        return null;
      }
      return parseNullDelimitedGitPaths(run("git", ["diff", "--name-only", "-z", `${tag}...${head}`])).filter(decidesChecks);
    },
    // The two trees compared, not their merge base: what the workflow commit
    // runs against what the source's check ran. Root package.json counts only
    // beyond Dure's own version, which every release's bookkeeping writes.
    toolingFilesChanged: (from, to) => {
      let changed;
      try {
        changed = parseNullDelimitedGitPaths(run("git", ["diff", "--name-only", "-z", "--no-renames", from, to]));
      } catch {
        return null;
      }
      const withoutVersion = (sha) => {
        const manifest = JSON.parse(run("git", ["show", `${sha}:package.json`]));
        delete manifest.version;
        return JSON.stringify(manifest);
      };
      return changed.filter((file) => {
        if (!isReleaseTooling(file)) return false;
        if (file !== "package.json") return true;
        try {
          return withoutVersion(from) !== withoutVersion(to);
        } catch {
          return true;
        }
      });
    },
  });
  return {
    ...evidence,
    firstParents: (sha, depth) =>
      git("rev-list", "--first-parent", ...(depth ? [`--max-count=${depth}`] : []), sha).split("\n"),
    // A Beta's checks, by what changed since the version `since`, or else a
    // run of every suite on both commits.
    sourceCi({ beta, since, sourceSha, workflowSha }) {
      if (!beta) {
        for (const sha of new Set([sourceSha, workflowSha])) evidence.exactCi(sha);
        return;
      }
      evidence.betaCi(sourceSha, { since });
      evidence.betaWorkflowCi(workflowSha, sourceSha, { since });
    },
  };
}
