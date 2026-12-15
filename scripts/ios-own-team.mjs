#!/usr/bin/env node

// `pnpm --dir mobile ios:own-team <dev|build|run> [Tauri options]` runs
// `tauri ios` for the Apple team and App ID in Signing.local.xcconfig, a file
// git ignores beside mobile/src-tauri/gen/apple/Signing.xcconfig. Xcode gives
// that file's values to the notification service extension and the App Group.
// Tauri signs the app itself from its own configuration, so this hands it the
// same team (APPLE_DEVELOPMENT_TEAM) and App ID (--config). Tauri then writes
// them into project.pbxproj; leave those lines out of commits.

import { spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { SIGNING_OVERRIDE, scrubTauriEnvironment } from "./ios-device-dev.mjs";

const repositoryRoot = path.dirname(path.dirname(fileURLToPath(import.meta.url)));
const SUBCOMMANDS = new Set(["dev", "build", "run"]);
// An Apple team ID is ten capital letters and digits.
const TEAM = /^[A-Z0-9]{10}$/;
// An App ID is two or more labels of letters, digits and hyphens.
const BUNDLE_IDENTIFIER = /^[A-Za-z0-9-]+(\.[A-Za-z0-9-]+)+$/;

/** The build settings an xcconfig assigns: `NAME = value` lines, `//` comments. */
export function xcconfigSettings(text) {
  const settings = new Map();
  for (const line of text.split(/\r?\n/)) {
    const match = /^\s*([A-Za-z_]\w*)\s*=\s*(.*?)\s*;?\s*$/.exec(line.replace(/\/\/.*/, ""));
    if (match) settings.set(match[1], match[2]);
  }
  return settings;
}

/** The team and App ID a Signing.local.xcconfig names, or every reason it names none. */
export function signingOverride(text) {
  const settings = xcconfigSettings(text);
  const team = settings.get("DURE_DEVELOPMENT_TEAM") ?? "";
  const bundleIdentifier = settings.get("DURE_BUNDLE_IDENTIFIER") ?? "";
  const problems = [];
  if (!TEAM.test(team)) {
    problems.push(`DURE_DEVELOPMENT_TEAM must be your ten-character Apple team ID${team ? `, not ${team}` : ""}`);
  }
  if (!BUNDLE_IDENTIFIER.test(bundleIdentifier)) {
    problems.push(
      `DURE_BUNDLE_IDENTIFIER must be an App ID of yours, such as com.example.dure${bundleIdentifier ? `, not ${bundleIdentifier}` : ""}`,
    );
  }
  if (problems.length > 0) throw new Error(`${SIGNING_OVERRIDE}: ${problems.join("; ")}`);
  return { team, bundleIdentifier };
}

function checkSubcommand([subcommand]) {
  if (!SUBCOMMANDS.has(subcommand)) {
    throw new Error("usage: pnpm --dir mobile ios:own-team <dev|build|run> [Tauri options]");
  }
}

/** The pnpm arguments and environment that run `tauri ios` for `override`. */
export function ownTeamInvocation(argv, override, environment) {
  checkSubcommand(argv);
  const [subcommand, ...rest] = argv;
  const config = JSON.stringify({ identifier: override.bundleIdentifier });
  return {
    args: ["--dir", "mobile", "tauri", "ios", subcommand, "--config", config, ...rest],
    env: { ...scrubTauriEnvironment(environment), APPLE_DEVELOPMENT_TEAM: override.team },
  };
}

function readOverride() {
  try {
    return fs.readFileSync(path.join(repositoryRoot, SIGNING_OVERRIDE), "utf8");
  } catch (error) {
    if (error.code !== "ENOENT") throw error;
    throw new Error(
      `${SIGNING_OVERRIDE} not found: create it with DURE_DEVELOPMENT_TEAM and DURE_BUNDLE_IDENTIFIER, as Signing.xcconfig beside it shows`,
    );
  }
}

export function runIosOwnTeam(argv = process.argv.slice(2)) {
  checkSubcommand(argv);
  const { args, env } = ownTeamInvocation(argv, signingOverride(readOverride()), process.env);
  const result = spawnSync(
    process.execPath,
    [path.join(repositoryRoot, "scripts/run-with-build-storage.mjs"), "mobile", "--", "corepack", "pnpm", ...args],
    { cwd: repositoryRoot, env, stdio: "inherit" },
  );
  if (result.error) throw result.error;
  return result.status ?? 1;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try {
    process.exitCode = runIosOwnTeam();
  } catch (error) {
    console.error(error.message);
    process.exitCode = 1;
  }
}
