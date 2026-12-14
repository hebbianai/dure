#!/usr/bin/env node
// Says on a pull request whose dependency audit failed (dependency-advisories.yml)
// whether the pull request changed what the failed audits read. When it didn't,
// main gives the same result: a new advisory against a shipped dependency, or an
// advisory source that did not answer. Maintainers fix that on main; the author
// has nothing to change.
//
//   node scripts/dependency-advisory-origin.mjs <file of failed audits>
//
// Each line of the file names one failed audit: `cargo <Cargo.lock>` or
// `npm <directory of a pnpm tree>`. The checkout is the pull request's merge
// commit, whose first parent is the main it was merged with. The summary is
// written only when it can say something for certain; the job fails either way.
import { execFileSync } from "node:child_process";
import { appendFileSync, existsSync, readFileSync } from "node:fs";
import { posix } from "node:path";
import { withoutLocalGitOverrides } from "./lib/git-environment.mjs";
import { gitDiffNameOnlyArgs, parseNullDelimitedGitPaths } from "./lib/push-gate-scope.mjs";

// What decides every audit's result besides its own tree: the job, with its
// pinned tools and the exceptions it records, the Node it installs (whose
// corepack runs the npm audit), the npm audit itself, and the settings both
// tools read from the repository root.
export const AUDIT_DEFINITION = Object.freeze([
  ".github/workflows/dependency-advisories.yml",
  ".node-version",
  ".cargo/audit.toml",
  ".npmrc",
  "scripts/audit-shipped-npm-packages.mjs",
]);
// What each kind of audit reads of its tree. The first file names the tree.
const TREE_READS = Object.freeze({
  cargo: (lockfile) => [lockfile],
  npm: (directory) =>
    ["pnpm-lock.yaml", "package.json", "pnpm-workspace.yaml", ".npmrc"].map((name) => posix.join(directory, name)),
});

export function parseFailedAudits(text) {
  return text
    .split("\n")
    .filter((line) => line.trim())
    .map((line) => {
      const [kind, tree, ...rest] = line.trim().split(/\s+/);
      if (!Object.hasOwn(TREE_READS, kind) || rest.length > 0) throw new Error(`unexpected failed audit: ${line}`);
      return { kind, tree };
    });
}

/**
 * Which failed audits read nothing that this pull request changes (fromMain),
 * and which read something it changes (fromChange). Null when it changes the
 * audit itself: then any failure can be its own.
 */
export function auditOrigin({ failed, changed }) {
  const touched = new Set(changed);
  if (AUDIT_DEFINITION.some((path) => touched.has(path))) return null;
  const changes = ({ kind, tree }) => TREE_READS[kind](tree).some((path) => touched.has(path));
  return { fromMain: failed.filter((audit) => !changes(audit)), fromChange: failed.filter(changes) };
}

/** The step summary for an origin, or null when there is nothing certain to say. */
export function originSummary(origin) {
  if (!origin || origin.fromMain.length + origin.fromChange.length === 0) return null;
  const names = (audits) => audits.map(({ kind, tree }) => `\`${TREE_READS[kind](tree)[0]}\``).join(", ");
  const paragraphs = [];
  if (origin.fromMain.length > 0) {
    paragraphs.push(
      `**Not from this pull request:** it changes nothing that the audit of ${names(origin.fromMain)} reads, ` +
        "so main gives the same result. That is a new advisory against a shipped dependency, or an advisory " +
        "source that did not answer. Maintainers fix it on main, and you don't need to change anything. Once " +
        "main passes again, push again to rerun the checks; an empty commit " +
        "(`git commit --allow-empty -m \"ci: rerun\"`) is enough.",
    );
  }
  if (origin.fromChange.length > 0) {
    paragraphs.push(
      `This pull request changes what the audit of ${names(origin.fromChange)} reads. ` +
        "The audit's log above names the advisories and the versions that fix them.",
    );
  }
  return `${paragraphs.join("\n\n")}\n`;
}

/** The paths that the pull request's merge commit changes on top of main. */
function changedByMergeCommit(cwd = process.cwd()) {
  const git = (args) =>
    execFileSync("git", args, {
      cwd,
      env: withoutLocalGitOverrides(),
      maxBuffer: 32 * 1024 * 1024,
      stdio: ["ignore", "pipe", "pipe"],
    });
  const parents = git(["rev-list", "--parents", "-n", "1", "HEAD"]).toString().trim().split(" ").slice(1);
  if (parents.length !== 2) throw new Error(`the checkout has ${parents.length} parents, not a merge commit's two`);
  return parseNullDelimitedGitPaths(git(gitDiffNameOnlyArgs(parents[0], "HEAD")));
}

if (import.meta.main) {
  const [file, ...extra] = process.argv.slice(2);
  if (!file || extra.length > 0) {
    console.error("Usage: node scripts/dependency-advisory-origin.mjs <file of failed audits>");
    process.exit(1);
  }
  const failed = existsSync(file) ? parseFailedAudits(readFileSync(file, "utf8")) : [];
  if (failed.length === 0) {
    console.log("No audit failed; a step before them did.");
  } else {
    let summary = null;
    try {
      summary = originSummary(auditOrigin({ failed, changed: changedByMergeCommit() }));
      if (!summary) console.log("This pull request changes the audit itself, so the failure can be its own.");
    } catch (error) {
      console.log(`Could not compare this pull request with main: ${error.message}`);
    }
    if (summary) {
      console.log(summary.trim());
      if (process.env.GITHUB_STEP_SUMMARY) appendFileSync(process.env.GITHUB_STEP_SUMMARY, summary);
    }
  }
}
