#!/usr/bin/env node
// What a maintainer does for a pull request whose author has no write access
// here (docs/maintainers/fork-pull-requests.md), with the maintainer's own `gh`
// login:
//
//   node scripts/fork-pr.mjs <number> --macos         set the label `ci: macos`, then start
//                                                     its runs again from the beginning
//   node scripts/fork-pr.mjs <number> --rerun-failed  rerun the failed jobs of its runs
//
// Both act on the newest runs of the pull request's head in the workflows that
// the label asks for: the public checks and the Windows installer.
import { execFileSync } from "node:child_process";
import { gitHubApi } from "./lib/github-api.mjs";
import { MACOS_LABEL } from "./lib/pull-request-macos-checks.mjs";
import { newestPullRequestRun, restartRun } from "./lib/pull-request-runs.mjs";
import { RELEASE_REPOSITORY } from "./lib/public-release-contract.mjs";

export const WORKFLOWS = Object.freeze(["public-repository.yml", "windows-desktop.yml"]);
const PASSED = new Set(["success", "skipped", "neutral"]);
const USAGE = "Usage: node scripts/fork-pr.mjs <pull request number> --macos|--rerun-failed";

const headOf = (api, repository, pullRequest) => api(`repos/${repository}/pulls/${pullRequest}`).head.sha;

/** The newest run of each workflow for the pull request's head: [workflow, run or null]. */
function headRuns({ api, repository, head }) {
  return WORKFLOWS.map((workflow) => [workflow, newestPullRequestRun({ api, repository, workflow, head })]);
}

/**
 * Sets the label, then starts each run of the head again from the beginning,
 * cancelling it first if it is still going: runs read the label when they
 * start. Resolves with one line per workflow.
 */
export async function askForMacosChecks({ api, gh, repository, pullRequest, sleep }) {
  // REST: `gh pr edit` reads fields of the pull request that GitHub retired, and fails.
  gh(["api", "--method", "POST", `repos/${repository}/issues/${pullRequest}/labels`, "-f", `labels[]=${MACOS_LABEL}`]);
  const head = headOf(api, repository, pullRequest);
  const lines = [`Set the label "${MACOS_LABEL}".`];
  for (const [workflow, run] of headRuns({ api, repository, head })) {
    if (!run) {
      lines.push(`${workflow}: no run of the head ${head}, so nothing to start again.`);
      continue;
    }
    const outcome = await restartRun({
      api, gh, repository, run, sleep, stillCurrent: () => headOf(api, repository, pullRequest) === head,
    });
    lines.push(
      outcome === "restarted"
        ? `${workflow}: started ${run.html_url} again, so that it reads the label.`
        : `${workflow}: a newer push has started its own checks, which read the label.`,
    );
  }
  return lines;
}

/** Reruns the failed jobs of each finished run of the head. Resolves with one line per workflow. */
export function rerunFailedJobs({ api, gh, repository, pullRequest }) {
  const head = headOf(api, repository, pullRequest);
  return headRuns({ api, repository, head }).map(([workflow, run]) => {
    if (!run) return `${workflow}: no run of the head ${head}.`;
    if (run.status !== "completed") return `${workflow}: ${run.html_url} is still running; run this again once it ends.`;
    if (PASSED.has(run.conclusion)) return `${workflow}: ${run.html_url} passed.`;
    gh(["run", "rerun", String(run.id), "--repo", repository, "--failed"]);
    return `${workflow}: reran the failed jobs of ${run.html_url}.`;
  });
}

if (import.meta.main) {
  const [pullRequest, mode, ...rest] = process.argv.slice(2);
  if (!/^[1-9]\d*$/.test(pullRequest ?? "") || !["--macos", "--rerun-failed"].includes(mode) || rest.length > 0) {
    console.error(USAGE);
    process.exit(1);
  }
  const context = {
    api: gitHubApi,
    gh: (args) => execFileSync("gh", args, { stdio: ["ignore", "inherit", "inherit"] }),
    repository: RELEASE_REPOSITORY,
    pullRequest,
  };
  try {
    const lines = mode === "--macos" ? await askForMacosChecks(context) : rerunFailedJobs(context);
    for (const line of lines) console.log(line);
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    process.exitCode = 1;
  }
}
