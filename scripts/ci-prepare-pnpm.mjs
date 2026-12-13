#!/usr/bin/env node
// Gives a CI job the pnpm that package.json pins:
//
//   node scripts/ci-prepare-pnpm.mjs
//
// Corepack downloads it on first use, checks its signature and keeps it, but
// asks only once. One broken connection then fails whichever step runs pnpm
// first. This downloads it before any step needs it, and asks again after a
// pause.
import { spawnSync } from "node:child_process";
import { setTimeout as delay } from "node:timers/promises";

const PAUSES_MS = [5_000, 20_000, 60_000];
const DOWNLOAD_TIMEOUT_MS = 60_000;

/** Null once corepack did what `subcommand` says, otherwise why it did not. */
function corepack(subcommand) {
  const options = { stdio: "inherit", timeout: DOWNLOAD_TIMEOUT_MS };
  // Windows runs corepack through its command file, which needs a shell. The
  // subcommands are this script's own words.
  const result = process.platform === "win32"
    ? spawnSync(`corepack ${subcommand}`, { ...options, shell: true })
    : spawnSync("corepack", [subcommand], options);
  if (result.error) return result.error.message;
  return result.status === 0 ? null : `exit ${result.status ?? result.signal}`;
}

export async function preparePnpm({ run = corepack, sleep = delay, log = console.log } = {}) {
  const enableFailure = run("enable");
  if (enableFailure) throw new Error(`corepack enable: ${enableFailure}`);
  for (let attempt = 0; ; attempt += 1) {
    const failure = run("install");
    if (!failure) return;
    const pause = PAUSES_MS[attempt];
    if (pause === undefined) {
      throw new Error(`the pinned pnpm could not be downloaded in ${attempt + 1} attempts: ${failure}`);
    }
    log(`The pinned pnpm was not downloaded (${failure}); asking again in ${pause / 1_000} s`);
    await sleep(pause);
  }
}

if (import.meta.main) {
  await preparePnpm().catch((error) => {
    console.error(`prepare pnpm: ${error.message}`);
    process.exitCode = 1;
  });
}
