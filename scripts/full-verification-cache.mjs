#!/usr/bin/env node
// The previous night's Cargo builds of the dependencies, for the Mac parts of
// the full verification of main (#3630).
//
// A Mac part restores the newest copy for its part, toolchain, workflow file
// and week into a folder of its own, takes it into the leased Cargo target, and
// cargo rebuilds what changed since. At its end the part keeps only the builds
// of the dependencies from crates.io and git, since this repository's own
// crates change every night and take most of the room, and saves them if they
// fit. A part that failed saves them too, since it goes on after a failed
// command and so builds them, and after a restore its older copy is gone by
// then. A copy from a part that stopped partway lacks some; cargo builds those
// each night until the dependencies change or Sunday's clean run.
// The cache never:
//
// - restores on the Sunday night run, which builds clean and starts the week's
//   copies, so that a pass that only holds with the cache lasts a week at most;
// - saves from a run started by hand, from a part that was cancelled, ran out
//   of time or never started, or a copy that keeps no build;
// - saves a copy that does not fit under the repository's cache limit beside
//   every other cache, since GitHub would evict the least recently used ones.
//   A part later in line leaves room for app-core's copy, since app-core's gate
//   is the night's floor;
// - gets read by a release: no other workflow uses its prefix.
//
// The Mac jobs hold no token that can change the repository's Actions, so they
// delete no copy. The workflow's Linux job deletes a part's older copies once
// that part has taken in the week's newest copy, or found none to restore, and
// the part saves about an hour later. A copy for tonight's exact dependencies
// stays, and is not saved again; so does a copy that could not be restored.
// The merge queue's cleanup (`removeReplacedCopies` in lib/main-caches.mjs)
// also removes a copy that a newer one of the same week replaced; both keep a
// part's newest copy. A missing or unreadable copy, or a lookup that fails,
// means a clean build or no save, never a failed night.
//
//   node scripts/full-verification-cache.mjs plan|adopt|room|report <part>
import { execFileSync, spawn } from "node:child_process";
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
// The least room kept free under the limit for what other workflows save while
// a part saves; the largest cache of another workflow, when that is more.
export const MARGIN_BYTES = 256 * MiB;
// The least room kept for a part earlier in line until its copy of the night
// is saved, when no copy of its own says more: app-core's first copy took
// 548 MiB (#3630).
export const HELD_BYTES = 768 * MiB;
// The repository's Actions cache limit, from its settings. A job's token can't
// read it (GET /actions/cache/storage-limit takes a personal token), so it is
// kept here: lower it here before the setting is lowered.
export const LIMIT_GB = 15;
// GitHub's limit is in GB, read here as 10^9 bytes, the smaller reading.
const GB = 1e9;
const LOOKUP_MS = 15_000;
const PACK_MS = 10 * 60_000;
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

/**
 * The names that the builds of the dependencies from crates.io and git carry.
 * A crate that any lockfile builds from this repository's source, a workspace
 * member or a vendored copy (`vendor/tauri-runtime`), keeps no build.
 */
export function dependencyNames(lockTexts) {
  const external = new Set();
  const own = new Set();
  for (const text of lockTexts) {
    // Each `[[package]]` entry, as externalLockEntries splits them.
    for (const entry of text.split(/\n(?=\[\[package\]\]\n)/)) {
      const name = /^name = "([^"]+)"$/m.exec(entry)?.[1];
      if (name) (/^source = /m.test(entry) ? external : own).add(name);
    }
  }
  const names = new Set();
  for (const name of external) {
    if (own.has(name)) continue;
    const crate = name.replaceAll("-", "_");
    names.add(name).add(crate).add(`lib${crate}`);
  }
  return names;
}

const PROFILE = new Set(["build", ".fingerprint", "deps"]);
const remove = (file) => fs.rmSync(file, { recursive: true, force: true });
const directories = (folder) =>
  fs.existsSync(folder) ? fs.readdirSync(folder, { withFileTypes: true }).filter((entry) => entry.isDirectory()) : [];
// `libserde-1a2b3c.rlib`, `serde-1a2b3c.d`, `.fingerprint/serde-1a2b3c`.
const named = (names, built) => names.has(built) || (built.lastIndexOf("-") > 0 && names.has(built.slice(0, built.lastIndexOf("-"))));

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
      // A library can have a name of its own (`utf-8` builds `libutf8`); a
      // dependency's fingerprint names it (`.fingerprint/utf-8-1a2b3c/lib-utf8`).
      const kept = new Set(names);
      const fingerprints = path.join(file, ".fingerprint");
      for (const unit of directories(fingerprints).filter(({ name }) => named(names, name))) {
        for (const stamp of fs.readdirSync(path.join(fingerprints, unit.name))) {
          const library = /^lib-(.+?)(\.json)?$/.exec(stamp)?.[1];
          if (library) kept.add(library).add(`lib${library}`);
        }
      }
      for (const part of fs.readdirSync(file, { withFileTypes: true })) {
        const folder = path.join(file, part.name);
        if (!part.isDirectory() || !PROFILE.has(part.name)) {
          remove(folder);
          continue;
        }
        for (const built of fs.readdirSync(folder)) {
          if (!named(kept, built)) remove(path.join(folder, built));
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

/** Whether `folder` holds any file but the Cargo target's `CACHEDIR.TAG`. */
const holdsBuild = (folder) =>
  fs.readdirSync(folder, { withFileTypes: true }).some((entry) => (entry.isDirectory() ? holdsBuild(path.join(folder, entry.name)) : entry.name !== "CACHEDIR.TAG"));

/** The bytes of the files under `folder`. */
export function folderSize(folder) {
  let total = 0;
  for (const entry of fs.readdirSync(folder, { withFileTypes: true })) {
    const file = path.join(folder, entry.name);
    total += entry.isDirectory() ? folderSize(file) : fs.lstatSync(file).size;
  }
  return total;
}

/**
 * The bytes of the folder's archive, packed as actions/cache packs it (zstd
 * without its long mode), or NaN. A pack that runs out of time is stopped with
 * its whole process group.
 */
export function packedSize(folder, { timeoutMs = PACK_MS } = {}) {
  return new Promise((resolve) => {
    let out = "";
    const child = spawn("bash", ["-o", "pipefail", "-c", 'tar -cf - -C "$1" . | zstd -T0 -q -c | wc -c', "bash", folder], {
      detached: true,
      stdio: ["ignore", "pipe", "ignore"],
    });
    const timer = setTimeout(() => {
      try {
        process.kill(-child.pid, "SIGKILL");
      } catch {}
    }, timeoutMs);
    child.stdout.on("data", (chunk) => {
      out += chunk;
    });
    child.on("error", () => {
      clearTimeout(timer);
      resolve(Number.NaN);
    });
    child.on("close", (status) => {
      clearTimeout(timer);
      resolve(status === 0 ? Number.parseInt(out.trim(), 10) : Number.NaN);
    });
  });
}

/** About what the folder's archive takes; without zstd, the folder's own size, which is more. */
export async function archiveSize(folder, { pack = packedSize } = {}) {
  const bytes = await pack(folder);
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

/** Every cache of the repository, on every ref. The list is current; the usage figure lags by minutes. */
async function listCaches(environment, fetch) {
  const caches = [];
  for (let page = 1; page <= 20; page++) {
    const { total_count: total, actions_caches: listed } = await api(environment, `/actions/caches?per_page=100&page=${page}`, { fetch });
    if (!Number.isInteger(total) || !Array.isArray(listed)) throw new Error("the cache list answered without its caches");
    for (const { key, ref, size_in_bytes: size } of listed) {
      if (typeof key !== "string" || !Number.isFinite(size) || size < 0) throw new Error("the cache list answered a cache without its size");
      caches.push({ key, ref, size });
    }
    if (caches.length >= total) return caches;
    if (listed.length === 0) throw new Error("the cache list changed while it was read");
  }
  throw new Error("the cache list has more than 2,000 caches");
}

/**
 * The repository's cache limit and use, the largest cache of another workflow,
 * and the nightly's copies on this ref; `{ error }` if they could not be read.
 */
export async function readBudget(environment, { fetch = globalThis.fetch } = {}) {
  try {
    const caches = await listCaches(environment, fetch);
    const ours = ({ key }) => key.startsWith(`${CACHE_PREFIX}-`);
    return {
      limitBytes: LIMIT_GB * GB,
      usageBytes: caches.reduce((total, { size }) => total + size, 0),
      largestBytes: Math.max(0, ...caches.filter((cache) => !ours(cache)).map(({ size }) => size)),
      copies: caches.filter((cache) => cache.ref === environment.GITHUB_REF && ours(cache)),
    };
  } catch (error) {
    return { error: message(error) };
  }
}

/** The bytes of the largest copy each part earlier in line than `part` has. */
export function aheadSizes(part, budget) {
  const ahead = CACHED_PARTS.slice(0, CACHED_PARTS.indexOf(part));
  return Object.fromEntries(
    ahead.map((name) => [name, Math.max(0, ...(budget.copies ?? []).filter(({ key }) => key.startsWith(`${CACHE_PREFIX}-${name}-`)).map(({ size }) => size))]),
  );
}

/**
 * Whether `part` saves its copy of tonight, of `size` bytes, and why, with the
 * bytes it had free when that depended on the room. `ahead` is what each part
 * earlier in line took before tonight.
 */
export function roomDecision({ part, key, size, budget, byHand, ahead = {} }) {
  if (budget.error) return { save: false, reason: `No copy saved: the room under the cache limit could not be read (${budget.error})` };
  const keys = budget.copies.map((copy) => copy.key);
  if (keys.includes(key)) return { save: false, reason: "No copy saved: tonight's copy is saved already" };
  // A part earlier in line keeps its room until its copy of the night is saved.
  const own = `${CACHE_PREFIX}-${part}-`;
  const waiting = CACHED_PARTS.slice(0, CACHED_PARTS.indexOf(part)).filter((name) => !keys.includes(`${CACHE_PREFIX}-${name}-${key.slice(own.length)}`));
  const held = waiting.reduce((total, name) => total + Math.max(HELD_BYTES, ahead[name] ?? 0), 0);
  const free = budget.limitBytes - budget.usageBytes - Math.max(MARGIN_BYTES, budget.largestBytes ?? 0) - held;
  const room = `${mib(Math.max(0, free))} free under the ${budget.limitBytes / GB} GB limit${held > 0 ? `, after ${mib(held)} kept for ${waiting.join(" and ")}` : ""}`;
  if (byHand) return { save: false, free, reason: `No copy saved: a run started by hand saves none. Tonight's would take ${mib(size)}, with ${room}` };
  if (size > free) return { save: false, free, reason: `Skipped for room: tonight's copy takes ${mib(size)}, with ${room}` };
  return { save: true, free, reason: room };
}

/** The line the part's summary gets. */
export function reportLine({ state, jobStatus, saved }) {
  const used = state.used ?? "Not used: the cache step failed";
  const kept =
    state.save === true
      ? saved
        ? `Saved tonight's copy, ${mib(saved.size)}; there was ${state.room}`
        : "The save of tonight's copy did not finish"
      : (state.room ?? (jobStatus === "success" ? "No copy saved: the cache step failed" : "No copy saved: the part did not run to its end"));
  return `**Build cache:** ${used}. ${kept}.`;
}

function output(values, environment) {
  if (!environment.GITHUB_OUTPUT) return;
  fs.appendFileSync(environment.GITHUB_OUTPUT, Object.entries(values).map(([name, value]) => `${name}=${value ?? ""}\n`).join(""));
}

const SUNDAY_LINE = "Not restored: the Sunday night run builds without the cache";

export async function run(
  command,
  part,
  {
    environment = process.env,
    now = new Date(),
    fetch = globalThis.fetch,
    cwd = repository,
    pack = packedSize,
    pause = (ms) => new Promise((resolve) => setTimeout(resolve, ms)),
  } = {},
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
      const clean = cleanNight({ event: environment.GITHUB_EVENT_NAME, now });
      // Before the Linux job deletes the older copies, which waits for every
      // part's plan: what the parts earlier in line took, and whether the week
      // has a copy to restore.
      const budget = await readBudget(environment, { fetch });
      record({
        ...keys,
        clean,
        ahead: budget.error ? {} : aheadSizes(part, budget),
        listed: budget.error ? null : budget.copies.some(({ key }) => key.startsWith(keys.restoreKey)),
        ...(clean ? { used: SUNDAY_LINE } : {}),
      });
      // The Sunday run still runs the restore step, with a key no copy has, so
      // that the Linux job deletes the older copies once it has finished.
      output(
        {
          restore: true,
          key: keys.key,
          "restore-from": clean ? `${CACHE_PREFIX}-${part}-clean-${environment.GITHUB_RUN_ID}-${environment.GITHUB_RUN_ATTEMPT}` : keys.key,
          "restore-key": clean ? "" : keys.restoreKey,
        },
        environment,
      );
    } catch (error) {
      record({ used: `Not used: the cache could not be planned (${message(error)})` });
      output({ restore: false }, environment);
    }
  } else if (command === "adopt") {
    // After the restore step: what it found, if anything, goes into the target.
    // `done` lets the Linux job delete the part's older copies: once the
    // week's newest copy is taken in, or there was none to restore. A copy for
    // tonight's exact dependencies stays, since tonight's would take its key
    // and its room (#3630). actions/cache answers a download that failed with
    // a warning and no match, so a copy that the week had and that was not
    // restored stays too.
    let done = false;
    try {
      if (state.clean) {
        remove(staging);
        done = true;
      } else if (environment.MATCHED_KEY) {
        moveContents(staging, leasedTarget(environment));
        const exact = environment.CACHE_HIT === "true";
        record({ used: exact ? "Used the copy for these exact dependencies" : "Used the week's newest copy; cargo rebuilt what changed since" });
        done = !exact;
      } else {
        remove(staging);
        record({
          used:
            state.listed === false
              ? "Not used: no copy yet this week for this part, toolchain and workflow, so a clean build"
              : state.listed
                ? "Not used: the week's copy could not be restored, so a clean build"
                : "Not used: no copy was restored, so a clean build",
        });
        done = state.listed === false;
      }
    } catch (error) {
      record({ used: `Used in part: the restored copy could not all be taken in (${message(error)})` });
    }
    output({ done }, environment);
  } else if (command === "room") {
    let decision;
    try {
      if (!state.key) throw new Error("the cache could not be planned");
      const target = leasedTarget(environment);
      prune(target, dependencyNames(trackedLockfiles(cwd).map(({ text }) => text)));
      remove(staging);
      moveContents(target, staging);
      // A part that stopped before cargo ran leaves only the target's tag.
      if (!holdsBuild(staging)) throw new Error("the part built none of its dependencies");
      const choice = {
        part,
        key: state.key,
        budget: await readBudget(environment, { fetch }),
        byHand: environment.GITHUB_EVENT_NAME !== "schedule",
        ahead: state.ahead,
      };
      // The archive is smaller than the folder: it is packed to measure only
      // when the folder alone does not fit, or for a run by hand, which says
      // what it would take.
      const folder = folderSize(staging);
      const plain = roomDecision({ ...choice, size: folder, byHand: false });
      const measure = plain.free !== undefined && (choice.byHand || !plain.save);
      decision = roomDecision({ ...choice, size: measure ? await archiveSize(staging, { pack }) : folder });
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
        saved = (await readBudget(environment, { fetch })).copies?.find(({ key }) => key === state.key) ?? null;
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
