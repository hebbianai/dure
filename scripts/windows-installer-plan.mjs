#!/usr/bin/env node
// Decides whether windows-desktop.yml builds the installer. For a pull request it
// does when that changes what is particular to Windows
// (lib/windows-installer-paths.mjs), or when somebody asks for everything that
// needs a Mac (the labels in lib/pull-request-macos-checks.mjs). If GitHub can't
// be read it builds, and so does every run without a pull request.
import { appendFileSync } from "node:fs";
import { gitHubApi } from "./lib/github-api.mjs";
import { howToAskForMacosChecks, macosRequest } from "./lib/pull-request-macos-checks.mjs";
import { particularToWindows } from "./lib/windows-installer-paths.mjs";

const PER_PAGE = 100;
// GitHub lists at most this many files of a pull request.
const FILE_LIMIT = 3_000;

function changedPaths({ api, repository, pullRequest }) {
  const paths = [];
  for (let page = 1; page * PER_PAGE <= FILE_LIMIT; page += 1) {
    const files = api(`repos/${repository}/pulls/${pullRequest}/files?per_page=${PER_PAGE}&page=${page}`);
    if (!Array.isArray(files)) throw new Error("the list of changed files is incomplete");
    // A rename leaves its old path behind, which is a change there too.
    paths.push(...files.flatMap((file) => [file.filename, file.previous_filename].filter(Boolean)));
    if (files.length < PER_PAGE) return paths;
  }
  throw new Error(`more than ${FILE_LIMIT - 1} files changed`);
}

/** Why this pull request builds the Windows installer, or null when it doesn't. */
export function windowsInstallerReason({ api, repository, pullRequest }) {
  const request = macosRequest({ api, repository, pullRequest });
  if (request) return request;
  try {
    const path = changedPaths({ api, repository, pullRequest }).find(particularToWindows);
    return path ? `it changes ${path}` : null;
  } catch (error) {
    return `its changes could not be read (${String(error?.stderr || error?.message || error).trim().split("\n")[0]})`;
  }
}

if (import.meta.main) {
  const {
    CI_FROM_FORK: fromFork,
    GITHUB_OUTPUT,
    GITHUB_REPOSITORY: repository,
    GITHUB_STEP_SUMMARY,
    PULL_REQUEST: pullRequest,
  } = process.env;
  if (!GITHUB_OUTPUT || !repository || !/^(?:[1-9]\d*)?$/.test(pullRequest ?? "-") || process.argv.length > 2) {
    console.error(
      "Usage: GITHUB_OUTPUT=<file> GITHUB_REPOSITORY=<owner>/<name> PULL_REQUEST=<number or empty> " +
        "[CI_FROM_FORK=true] node scripts/windows-installer-plan.mjs",
    );
    process.exit(1);
  }
  const reason = pullRequest
    ? windowsInstallerReason({ api: gitHubApi, repository, pullRequest })
    : "it was started for that";
  appendFileSync(GITHUB_OUTPUT, `build=${reason !== null}\n`);
  const how = howToAskForMacosChecks({ fromFork: fromFork === "true", workflow: "windows-desktop.yml" });
  const message = reason
    ? `This run builds the Windows installer: ${reason}.`
    : "This pull request changes nothing particular to Windows, so it doesn't build the installer. " +
      `A scheduled run builds main every night. To build it on this pull request, ${how}.`;
  console.log(message);
  if (GITHUB_STEP_SUMMARY) appendFileSync(GITHUB_STEP_SUMMARY, `${message}\n`);
}
