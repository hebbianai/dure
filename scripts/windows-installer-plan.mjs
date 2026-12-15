#!/usr/bin/env node
// Decides whether windows-desktop.yml builds the installer. A pull request builds
// it only when somebody asks for everything that needs a Mac (the labels in
// lib/pull-request-macos-checks.mjs): its inputs take a hosted macOS runner for 17
// minutes, which the merge queue would otherwise wait for (#1598). The nightly run
// builds main and opens an issue when that fails. If the labels can't be read it
// builds, and so does every run without a pull request.
import { appendFileSync } from "node:fs";
import { gitHubApi } from "./lib/github-api.mjs";
import { howToAskForMacosChecks, MACOS_LABEL, macosRequest } from "./lib/pull-request-macos-checks.mjs";

/** Why this pull request builds the Windows installer, or null when it doesn't. */
export function windowsInstallerReason({ api, repository, pullRequest }) {
  return macosRequest({ api, repository, pullRequest });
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
    : `A pull request builds the Windows installer only with the label "${MACOS_LABEL}". ` +
      `A scheduled run builds main every night. To build it on this pull request, ${how}.`;
  console.log(message);
  if (GITHUB_STEP_SUMMARY) appendFileSync(GITHUB_STEP_SUMMARY, `${message}\n`);
}
