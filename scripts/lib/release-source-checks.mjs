// The checks a release's source and workflow commit need, with what they read
// from the release's own checkout: which files changed since the version a
// Beta follows and which version that is, which release tooling differs between
// two commits, and main's history below the workflow commit, where a Beta looks
// for its source (#2866). Also which source a published release may have (#1598).
import assert from "node:assert/strict";
import { decidesChecks, parseNullDelimitedGitPaths } from "./push-gate-scope.mjs";
import { listReleases } from "./public-release-contract.mjs";
import { isReleaseTooling, normalizeFullCommitSha, releaseCiEvidence } from "./release-gate.mjs";
import { releaseTagsNewestFirst } from "./release-version-floor.mjs";
import { mainChecksReach, readCheckedMain } from "../public-ci.mjs";

// How far below main's head a Beta looks for a checked commit to build.
export const BETA_SOURCE_DEPTH = 30;

/**
 * releaseCiEvidence's checks for `repository`, read through `gh` and `api` as
 * it takes them, `git(...args)` (git's trimmed output) and `run(program, args)`
 * (a program's output), both of which throw when the program fails. Besides
 * those checks it gives `firstParents(sha, depth)`, a commit and those below
 * it along first parents, newest first and at most `depth` when given,
 * `followedTag(version, sha)`, the release whose checks `sha`'s are compared
 * with, `tagHas(tag, sha)`, whether that release already has a commit, `sourceCi`, the checks of one release's source and workflow commit,
 * `contains(head, base)`, whether a commit, or main, is `base` or has it in its
 * history, and `requirePublishableSource`, what publication asks of a source.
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
  const contains = (head, base) => {
    const comparison = api(`repos/${repository}/compare/${base}...${head}`);
    return comparison.base_commit.sha === base && ["identical", "ahead"].includes(comparison.status);
  };
  return {
    ...evidence,
    contains,
    // A draft can be built from any source, and takes a version either way. What
    // people get comes from main, also when somebody made the release public by
    // hand and a feed is about to offer it. A draft never lacks what the newest
    // published release brought them; a public one may be older than that.
    requirePublishableSource(tag, sourceSha, { draft }) {
      assert(contains("main", sourceSha),
        `release_source_outside_main: ${tag} was built from ${sourceSha}, which is not in main's history; only a release of main reaches people`);
      if (!draft) return;
      const [newest] = releaseTagsNewestFirst(
        listReleases(api).filter((entry) => entry.draft === false).map((entry) => ({ ref: `refs/tags/${entry.tag_name}` })),
      );
      if (!newest) return;
      const { sha } = api(`repos/${repository}/git/ref/tags/${newest}`).object;
      const published = normalizeFullCommitSha(api(`repos/${repository}/commits/${sha}`).parents[0].sha);
      assert(contains(sourceSha, published),
        `release_source_lacks_published: ${tag} was built from ${sourceSha}, which does not contain ${published}, the source of the published ${newest}; it stays a draft`);
    },
    firstParents: (sha, depth) =>
      git("rev-list", "--first-parent", ...(depth ? [`--max-count=${depth}`] : []), sha).split("\n"),
    // The newest release tag, from `version` down, that stepped from a commit in
    // `sha`'s history. A draft built from a branch numbers the next version, but
    // main's changes since the last release of main are what a Beta of main has
    // to have checked (#1598). Without `version`'s tag here, or any such tag, it
    // is `version`'s, and checkFilesChanged can't tell or compares with that.
    followedTag(version, sha) {
      const refs = git("for-each-ref", "--format=%(refname)", "refs/tags/v*").split("\n");
      const tags = releaseTagsNewestFirst(refs.map((ref) => ({ ref })));
      const newest = `v${version}`;
      const from = tags.indexOf(newest);
      const followed = from < 0 ? undefined : tags.slice(from).find((tag) => {
        try {
          git("merge-base", "--is-ancestor", `refs/tags/${tag}^`, sha);
          return true;
        } catch {
          return false;
        }
      });
      return followed ?? newest;
    },
    // Whether the release `tag` already has `sha`: its tag commit is `sha` or
    // has it in its history. A tag this checkout lacks has nothing.
    tagHas(tag, sha) {
      try {
        git("merge-base", "--is-ancestor", sha, `refs/tags/${tag}^{commit}`);
        return true;
      } catch {
        return false;
      }
    },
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
