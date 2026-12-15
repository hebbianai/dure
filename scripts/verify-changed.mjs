#!/usr/bin/env node
// Runs the quick checks of a change, compared, as CI compares, with the commit
// where HEAD left the upstream main: the architecture check, the frontend tests
// that import a changed src file, and the script tests the change selects. It
// then lists the other suites `pnpm gate:scope` selects.
//
// Usage: pnpm verify:changed
import { spawnSync } from "node:child_process";
import { existsSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import {
  collectChangedPaths,
  collectScopeEvidence,
  describeScope,
  suiteLines,
} from "./gate-scope.mjs";
import { withoutLocalGitOverrides } from "./lib/git-environment.mjs";
import {
  describePushGateNeeds,
  pushGateNeeds,
  pushGateRunsOn,
} from "./lib/push-gate-contract.mjs";
import { startableCommand } from "./lib/startable-command.mjs";
import { upstreamForkPoint } from "./lib/upstream-main.mjs";

// The suite this command runs whole where this computer can: its step is
// verify:push:script-tests's runner with the same base.
const SCRIPT_TESTS = "script-tests";

/**
 * The checks to run for these changed paths and the scopes they select, each
 * compared with `forkPoint`. A change that selects no scope needs none.
 */
export function verifyChangedSteps({ forkPoint, paths, scopes, pathExists = existsSync }) {
  if (scopes.length === 0) return [];
  const steps = [
    {
      label: "architecture check",
      command: process.execPath,
      args: ["scripts/check-architecture-fitness.mjs"],
      env: { DURE_ARCHITECTURE_BASE_SHA: forkPoint },
    },
  ];
  // A deleted file has no test to relate.
  const sources = paths.filter((path) => path.startsWith("src/") && pathExists(path));
  if (sources.length > 0) {
    steps.push({
      label: `frontend tests related to ${sources.length} changed src file(s)`,
      command: "corepack",
      args: ["pnpm", "exec", "vitest", "related", "--run", "--project", "src", ...sources],
      env: {},
    });
  }
  if (scopes.includes(SCRIPT_TESTS)) {
    steps.push({
      label: "script tests",
      scope: SCRIPT_TESTS,
      needs: pushGateNeeds(SCRIPT_TESTS),
      command: process.execPath,
      args: ["scripts/run-changed-script-tests.mjs"],
      env: { DURE_VERIFICATION_BASE_SHA: forkPoint },
    });
  }
  return steps;
}

/**
 * Runs every step this computer (`here`) can run from the repository root
 * `root`, then lists the suites left to run; returns the exit code.
 */
export function verifyChanged({
  root = process.cwd(),
  environment = withoutLocalGitOverrides(),
  forkPoint = upstreamForkPoint,
  collect = collectChangedPaths,
  run = spawnSync,
  log = console.log,
  pathExists = existsSync,
  here = { platform: process.platform, arch: process.arch },
} = {}) {
  const fork = forkPoint(root, { environment });
  if (!fork.sha) {
    log(`verify:changed: can't find where HEAD left the upstream main: ${fork.reason}.`);
    log("Fetch the upstream main; CONTRIBUTING.md#repository-map says how.");
    return 2;
  }
  const change = collect(fork.sha, environment);
  const { scopes, commands } = describeScope(
    change.paths,
    collectScopeEvidence(change, environment),
  );
  log(
    `verify:changed — ${change.paths.length} changed path(s) since ${fork.sha.slice(0, 12)}, ` +
      `where HEAD left ${fork.ref}`,
  );
  if (scopes.length === 0) {
    log("\nThe change selects no check.");
    return 0;
  }
  const uncommitted = run("git", ["status", "--porcelain"], {
    cwd: root,
    encoding: "utf8",
    env: environment,
  });
  if (uncommitted.status === 0 && uncommitted.stdout.trim() !== "") {
    log("Uncommitted changes count here, except for the script tests, which choose from commits.");
  }

  const failed = [];
  const steps = verifyChangedSteps({
    forkPoint: fork.sha,
    paths: change.paths,
    scopes,
    pathExists: (path) => pathExists(join(root, path)),
  }).filter(({ needs }) => !needs || pushGateRunsOn(needs, here));
  for (const step of steps) {
    const needs = step.needs ? describePushGateNeeds(step.needs) : "";
    log(`\n▶ ${step.label}${needs ? ` (needs ${needs})` : ""}`);
    const { command, args } = startableCommand(step, { platform: here.platform, environment });
    const result = run(command, args, {
      cwd: root,
      env: { ...environment, ...step.env },
      stdio: "inherit",
    });
    if (result.error) log(`${step.command} could not start: ${result.error.message}`);
    if (result.error || result.status !== 0) failed.push(step.label);
  }

  const ran = new Set(steps.map(({ scope }) => scope));
  const remaining = commands.filter(({ scope }) => !ran.has(scope));
  if (remaining.length > 0) {
    log("\nThe change also selects these suites, which this command does not run:");
    for (const line of suiteLines(remaining, here)) log(line);
  }
  log(failed.length === 0 ? "\nverify:changed passed." : `\nverify:changed failed: ${failed.join(", ")}.`);
  return failed.length === 0 ? 0 : 1;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try {
    process.exitCode = verifyChanged();
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    process.exitCode = 2;
  }
}
