#!/usr/bin/env node
// The previous night's Cargo builds of the dependencies, for the Mac parts of
// the full verification of main (#3630).
//
// A Mac part restores the newest copy for its part, toolchain, workflow file
// and week into a folder of its own, takes it into the leased Cargo target, and
// cargo rebuilds what changed since. A part that passed keeps only the builds of
// the dependencies from crates.io and git, since this repository's own crates
// change every night and take most of the room, and saves them if they fit.
// The cache never:
//
// - restores on the Sunday night run, which builds clean and starts the week's
//   copies, so that a pass that only holds with the cache lasts a week at most;
// - saves from a run started by hand or from a part that did not pass;
// - saves a copy that does not fit under the repository's cache limit beside
//   every other cache, since GitHub would evict the least recently used ones.
//   A part later in line leaves room for app-core's copy, since app-core's gate
//   is the night's floor;
// - gets read by a release: no other workflow uses its prefix.
//
// The Mac jobs hold no token that can change the repository's Actions, so they
// delete no copy. The workflow's Linux job deletes a part's older copies once
// that part's restore has finished, and the part saves about an hour later. A
// missing or unreadable copy, or a lookup that fails, means a clean build or no
// save, never a failed night.
//
//   node scripts/full-verification-cache.mjs plan|adopt|room|report <part>
import { execFileSync, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { withoutLocalGitOverrides } from "./lib/git-environment.mjs";
import { externalLockEntries } from "./lib/main-caches.mjs";

export const CACHE_PREFIX = "full-verification";
/** The Mac parts that keep a copy, in the order they get the room. */
export const CACHED_PARTS = Object.freeze(["app-core", "hmux-and-desktop"]);
export const WORKFLOW = ".github/workflows/full-verification-of-main.yml";
/** The folder in the runner's temp that the copy is restored to and saved from. */
export const STAGING = "full-verification-build-cache";
const MiB = 1024 ** 2;
// What other workflows may save while a part saves, kept free under the limit.
export const MARGIN_BYTES = 256 * MiB;
// The room kept for a part earlier in line until its copy of the night is
// saved: about app-core's copy, with a quarter to spare.
export const HELD_BYTES = 1280 * MiB;
// GitHub's limit is in GB, read here as 10^9 bytes, the smaller reading.
const GB = 1e9;
const DEFAULT_LIMIT_GB = 10;
const LOOKUP_MS = 15_000;
const repository = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");

const mib = (bytes) => `${Math.round(bytes / MiB).toLocaleString("en-US")} MiB`;
const digest = (text, length) => createHash("sha256").update(text).digest("hex").slice(0, length);
const message = (error) => (error instanceof Error ? error.message : String(error));

/** The Sunday, in UTC, that starts the week of `now`, as YYYYMMDD. */
export function weekOf(now) {
  const sunday = new Date(Date.UTC(now.getUTCFullYear(), now.getUTCMonth(), now.getUTCDate() - now.getUTCDay()));
  return sunday.toISOString().slice(0, 10).replaceAll("-", "");
}

/** The Sunday night run builds without the cache. */
export const cleanNight = ({ event, now }) => event === "schedule" && now.getUTCDay() === 0;

/** The Cargo target the lease gave this job, `<profile>/<rustc hash>/target`. */
export function leasedTarget(environment) {
  const target = environment.CARGO_TARGET_DIR ?? "";
  if (!path.isAbsolute(target) || path.basename(target) !== "target" || !/^[0-9a-f]{16}$/.test(path.basename(path.dirname(target)))) {
    throw new Error(`the Cargo target ${JSON.stringify(target)} is not a leased one`);
  }
  return target;
}

/** The key of `part`'s copy tonight, and the start of the keys it may restore. */
export function cacheKeys({ part, workflowText, lockfiles, target, now }) {
  // The lease names the target's folder after `rustc -vV`.
  const rust = path.basename(path.dirname(target));
  const locks = digest(lockfiles.map(({ file, text }) => `${file}\n${externalLockEntries(text)}\n`).join(""), 12);
  const restoreKey = `${CACHE_PREFIX}-${part}-${digest(workflowText, 12)}-${rust}-w${weekOf(now)}-`;
  return { key: `${restoreKey}${locks}`, restoreKey };
}

/** Every Cargo.lock of the repository, in order. */
function trackedLockfiles(cwd) {
  return execFileSync("git", ["ls-files", "-z", "--", "*Cargo.lock"], { cwd, encoding: "utf8", env: withoutLocalGitOverrides() })
    .split("\0")
    .filter(Boolean)
    .sort()
    .map((file) => ({ file, text: fs.readFileSync(path.join(cwd, file), "utf8") }));
}

/** The names that the builds of the dependencies from crates.io and git carry. */
export function dependencyNames(lockTexts) {
  const names = new Set();
  for (const text of lockTexts) {
    for (const [, name] of externalLockEntries(text).matchAll(/^name = "([^"]+)"$/gm)) {
      const crate = name.replaceAll("-", "_");
      names.add(name).add(crate).add(`lib${crate}`);
    }
  }
  return names;
}

const PROFILE = new Set(["build", ".fingerprint", "deps"]);
const remove = (file) => fs.rmSync(file, { recursive: true, force: true });

/**
 * Keeps in a Cargo target only the builds named in `names`, in each profile
 * (`debug`) and each target's profiles (`aarch64-apple-ios/debug`); cargo
 * rebuilds the rest.
 */
export function prune(target, names, depth = 0) {
  for (const entry of fs.readdirSync(target, { withFileTypes: true })) {
    const file = path.join(target, entry.name);
    if (!entry.isDirectory()) {
      if (entry.name !== "CACHEDIR.TAG") remove(file);
    } else if ([...PROFILE].some((name) => fs.existsSync(path.join(file, name)))) {
      for (const part of fs.readdirSync(file, { withFileTypes: true })) {
        const folder = path.join(file, part.name);
        if (!part.isDirectory() || !PROFILE.has(part.name)) {
          remove(folder);
          continue;
        }
        // `libserde-1a2b3c.rlib`, `serde-1a2b3c.d`, `.fingerprint/serde-1a2b3c`.
        for (const built of fs.readdirSync(folder)) {
          if (!names.has(built) && !names.has(built.slice(0, built.lastIndexOf("-")))) remove(path.join(folder, built));
        }
      }
    } else if (depth === 0) {
      prune(file, names, 1);
      if (fs.readdirSync(file).length === 0) fs.rmdirSync(file);
    } else {
      remove(file);
    }
  }
}

/** Moves what `from` holds into `to`, whose own permissions stay. */
export function moveContents(from, to) {
  fs.mkdirSync(to, { recursive: true, mode: 0o700 });
  for (const name of fs.readdirSync(from)) {
    if (!fs.existsSync(path.join(to, name))) fs.renameSync(path.join(from, name), path.join(to, name));
  }
}

/** The bytes of the files under `folder`. */
export function folderSize(folder) {
  let total = 0;
  for (const entry of fs.readdirSync(folder, { withFileTypes: true })) {
    const file = path.join(folder, entry.name);
    total += entry.isDirectory() ? folderSize(file) : fs.lstatSync(file).size;
  }
  return total;
}

/** About what the folder's archive takes, packed as actions/cache packs it. */
export function archiveSize(folder, { spawn = spawnSync } = {}) {
  const packed = spawn(
    "bash",
    ["-o", "pipefail", "-c", 'tar -cf - -C "$1" . | zstd -T0 --long=30 -q -c | wc -c', "bash", folder],
    { encoding: "utf8", timeout: 10 * 60_000 },
  );
  const bytes = packed.status === 0 ? Number.parseInt(packed.stdout.trim(), 10) : Number.NaN;
  // Without zstd, the folder's own size, which is more than its archive.
  return bytes > 0 ? bytes : folderSize(folder);
}

async function api(environment, route, { method = "GET", fetch = globalThis.fetch } = {}) {
  const response = await fetch(`${environment.GITHUB_API_URL || "https://api.github.com"}/repos/${environment.GITHUB_REPOSITORY}${route}`, {
    method,
    headers: {
      accept: "application/vnd.github+json",
      authorization: `Bearer ${environment.GH_TOKEN}`,
      "x-github-api-version": "2022-11-28",
    },
    signal: AbortSignal.timeout(LOOKUP_MS),
  });
  if (!response.ok) throw new Error(`${method} ${route} answered ${response.status}`);
  return response.json();
}

/** The nightly's copies on this ref. */
const listCopies = (environment, fetch) =>
  api(environment, `/actions/caches?key=${CACHE_PREFIX}-&ref=${encodeURIComponent(environment.GITHUB_REF)}&per_page=100`, { fetch }).then(
    ({ actions_caches: caches }) => caches.filter(({ key }) => key.startsWith(`${CACHE_PREFIX}-`)),
  );

/** The repository's cache limit and use, and the nightly's copies; `{ error }` if they could not be read. */
export async function readBudget(environment, { fetch = globalThis.fetch } = {}) {
  try {
    const [usage, copies, limitGb] = await Promise.all([
      api(environment, "/actions/cache/usage", { fetch }),
      listCopies(environment, fetch),
      // Without the limit's own answer, GitHub's default, the smaller one.
      api(environment, "/actions/cache/storage-limit", { fetch }).then(
        ({ max_cache_size_gb: gb }) => (Number.isFinite(gb) && gb > 0 ? gb : DEFAULT_LIMIT_GB),
        () => DEFAULT_LIMIT_GB,
      ),
    ]);
    return { limitBytes: limitGb * GB, usageBytes: usage.active_caches_size_in_bytes, keys: copies.map(({ key }) => key) };
  } catch (error) {
    return { error: message(error) };
  }
}

/** Whether `part` saves its copy of tonight, of `size` bytes, and why. */
export function roomDecision({ part, key, size, budget, byHand }) {
  if (budget.error) return { save: false, reason: `No copy saved: the room under the cache limit could not be read (${budget.error})` };
  if (budget.keys.includes(key)) return { save: false, reason: "No copy saved: tonight's copy is saved already" };
  // A part earlier in line keeps its room until its copy of the night is saved.
  const own = `${CACHE_PREFIX}-${part}-`;
  const waiting = CACHED_PARTS.slice(0, CACHED_PARTS.indexOf(part)).filter(
    (name) => !budget.keys.includes(`${CACHE_PREFIX}-${name}-${key.slice(own.length)}`),
  );
  const free = budget.limitBytes - budget.usageBytes - MARGIN_BYTES - waiting.length * HELD_BYTES;
  const room = `${mib(Math.max(0, free))} free under the ${budget.limitBytes / GB} GB limit${
    waiting.length > 0 ? `, after ${mib(waiting.length * HELD_BYTES)} kept for ${waiting.join(" and ")}` : ""
  }`;
  if (byHand) return { save: false, reason: `No copy saved: a run started by hand saves none. Tonight's would take ${mib(size)}, with ${room}` };
  if (size > free) return { save: false, reason: `Skipped for room: tonight's copy takes ${mib(size)}, with ${room}` };
  return { save: true, reason: room };
}

/** The line the part's summary gets. */
export function reportLine({ state, jobStatus, saved }) {
  const used = state.used ?? "Not used: the cache step failed";
  const kept =
    state.save === true
      ? saved
        ? `Saved tonight's copy, ${mib(saved.size_in_bytes)}; there was ${state.room}`
        : "The save of tonight's copy did not finish, so the next night builds clean"
      : (state.room ?? (jobStatus === "success" ? "No copy saved: the cache step failed" : "No copy saved: the part did not pass"));
  return `**Build cache:** ${used}. ${kept}.`;
}

function output(values, environment) {
  if (!environment.GITHUB_OUTPUT) return;
  fs.appendFileSync(environment.GITHUB_OUTPUT, Object.entries(values).map(([name, value]) => `${name}=${value ?? ""}\n`).join(""));
}

export async function run(
  command,
  part,
  { environment = process.env, now = new Date(), fetch = globalThis.fetch, cwd = repository, pause = (ms) => new Promise((resolve) => setTimeout(resolve, ms)) } = {},
) {
  const temp = environment.RUNNER_TEMP ?? "";
  if (!path.isAbsolute(temp)) throw new Error("RUNNER_TEMP must be an absolute path");
  const staging = path.join(temp, STAGING);
  const stateFile = `${staging}.json`;
  const state = fs.existsSync(stateFile) ? JSON.parse(fs.readFileSync(stateFile, "utf8")) : {};
  const record = (facts) => fs.writeFileSync(stateFile, JSON.stringify({ ...state, ...facts }));
  if (command === "plan") {
    try {
      if (!CACHED_PARTS.includes(part)) throw new Error(`${part} keeps no copy`);
      const keys = cacheKeys({
        part,
        workflowText: fs.readFileSync(path.join(cwd, WORKFLOW), "utf8"),
        lockfiles: trackedLockfiles(cwd),
        target: leasedTarget(environment),
        now,
      });
      const restore = !cleanNight({ event: environment.GITHUB_EVENT_NAME, now });
      record({ ...keys, restore, ...(restore ? {} : { used: "Not restored: the Sunday night run builds without the cache" }) });
      output({ restore, key: keys.key, "restore-key": keys.restoreKey }, environment);
    } catch (error) {
      record({ restore: false, used: `Not used: the cache could not be planned (${message(error)})` });
      output({ restore: false }, environment);
    }
  } else if (command === "adopt") {
    // After the restore step: what it found, if anything, goes into the target.
    try {
      if (!environment.MATCHED_KEY) {
        remove(staging);
        record({ used: "Not used: no copy yet this week for this part, toolchain and workflow, so a clean build" });
      } else {
        moveContents(staging, leasedTarget(environment));
        record({
          used: environment.CACHE_HIT === "true" ? "Used the copy for these exact dependencies" : "Used the week's newest copy; cargo rebuilt what changed since",
        });
      }
    } catch (error) {
      record({ used: `Used in part: the restored copy could not all be taken in (${message(error)})` });
    }
  } else if (command === "room") {
    let decision;
    try {
      if (!state.key) throw new Error("the cache could not be planned");
      const target = leasedTarget(environment);
      prune(target, dependencyNames(trackedLockfiles(cwd).map(({ text }) => text)));
      remove(staging);
      moveContents(target, staging);
      const choice = { part, key: state.key, budget: await readBudget(environment, { fetch }), byHand: environment.GITHUB_EVENT_NAME !== "schedule" };
      // The archive is smaller than the folder, so a folder that fits needs no
      // packing before the save packs it.
      const size = folderSize(staging);
      const fits = roomDecision({ ...choice, size, byHand: false }).save;
      decision = roomDecision({ ...choice, size: fits && !choice.byHand ? size : archiveSize(staging) });
    } catch (error) {
      decision = { save: false, reason: `No copy saved: ${message(error)}` };
    }
    record({ save: decision.save, room: decision.reason });
    output({ save: decision.save }, environment);
  } else if (command === "report") {
    let saved = null;
    if (state.save === true) {
      // The save step warns rather than fails; the copy's listing says.
      for (let attempt = 0; attempt < 2 && !saved; attempt++) {
        if (attempt > 0) await pause(5000);
        saved = await listCopies(environment, fetch).then((copies) => copies.find(({ key }) => key === state.key), () => null);
      }
    }
    const line = reportLine({ state, jobStatus: environment.JOB_STATUS, saved });
    console.log(line);
    if (environment.GITHUB_STEP_SUMMARY) fs.appendFileSync(environment.GITHUB_STEP_SUMMARY, `\n${line}\n`);
  } else {
    throw new Error(`usage: full-verification-cache.mjs plan|adopt|room|report <part>`);
  }
  return 0;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const [command, part] = process.argv.slice(2);
  process.exitCode = await run(command, part);
}
