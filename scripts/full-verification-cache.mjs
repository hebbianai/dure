#!/usr/bin/env node
// The previous night's Cargo builds of the dependencies, for the Mac parts of
// the full verification of main (#3630).
//
// A Mac part downloads the newest copy for its part, toolchain, workflow file
// and week, an artifact of an earlier scheduled run of this workflow on main,
// takes it into the leased Cargo target, and cargo rebuilds what changed
// since. At its end the part keeps only the builds of the dependencies from
// crates.io and git, since this repository's own crates change every night and
// take most of the room, and keeps them as an artifact of its own run for a
// week. A part that failed keeps them too, since it goes on after a failed
// command and so builds them. A copy from a part that stopped partway lacks
// some; cargo builds those each night until the dependencies change or
// Sunday's clean run.
//
// The copies are artifacts, not entries in the Actions cache: the cache's room
// is shared with every other workflow, which fill it to its limit, and GitHub
// evicts the least recently used entries first, which a copy read once a night
// always is. An artifact counts against no shared room and expires by itself.
// Only a run's own jobs write its artifacts, so a copy comes only from a night
// of main. The copies never:
//
// - get restored on the Sunday night run, which builds clean and starts the
//   week's copies, so that a pass that only holds with the cache lasts a week
//   at most;
// - get kept from a run started by hand, from a part that was cancelled, ran
//   out of time or never started, or when they hold no build;
// - get read by a release: release.yml downloads only artifacts of its own
//   runs (scripts/release-dependencies.mjs).
//
// A missing or unreadable copy, or a lookup that fails, means a clean build or
// no copy kept, never a failed night.
//
//   node scripts/full-verification-cache.mjs plan|adopt|pack|report <part>
import { execFileSync, spawn } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { withoutLocalGitOverrides } from "./lib/git-environment.mjs";
import { externalLockEntries } from "./lib/main-caches.mjs";

export const CACHE_PREFIX = "full-verification";
/** The Mac parts that keep a copy. */
export const CACHED_PARTS = Object.freeze(["app-core", "hmux-and-desktop"]);
export const WORKFLOW = ".github/workflows/full-verification-of-main.yml";
/** The folder in the runner's temp that a copy is unpacked to and packed from. */
export const STAGING = "full-verification-build-cache";
/** The packed copy, in the runner's temp, as the save step keeps it. */
export const ARCHIVE = `${STAGING}.tar.zst`;
/** The folder in the runner's temp that the restore step downloads a copy to. */
export const DOWNLOAD = `${STAGING}-in`;
// The scheduled runs searched for the week's newest copy, newest first.
const RUNS = 10;
const MiB = 1024 ** 2;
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

/** The name of `part`'s copy tonight, and the start of the names it may restore. */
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

/**
 * Runs a bash pipeline with `args` as its `$1`, `$2`…; rejects with its first
 * line of errors, which names the cause. One that runs out of time is stopped
 * with its whole process group.
 */
function pipeline(script, args, { timeoutMs = PACK_MS } = {}) {
  return new Promise((resolve, reject) => {
    let errors = "";
    const child = spawn("bash", ["-o", "pipefail", "-c", script, "bash", ...args], { detached: true, stdio: ["ignore", "ignore", "pipe"] });
    const timer = setTimeout(() => {
      try {
        process.kill(-child.pid, "SIGKILL");
      } catch {}
    }, timeoutMs);
    child.stderr.on("data", (chunk) => {
      errors += chunk;
    });
    child.on("error", (error) => {
      clearTimeout(timer);
      reject(error);
    });
    child.on("close", (status, signal) => {
      clearTimeout(timer);
      if (status === 0) resolve();
      else reject(new Error(signal ? `it ran out of time after ${timeoutMs / 60_000} minutes` : errors.trim().split("\n")[0].trim() || `it exited with ${status}`));
    });
  });
}

/** Packs what `folder` holds into the zstd archive `archive`. */
export const packFolder = (folder, archive, options) => pipeline('tar -cf - -C "$1" . | zstd -T0 -q -c > "$2"', [folder, archive], options);

/** Unpacks the zstd archive `archive` into `folder`. */
export const unpackArchive = (archive, folder, options) =>
  pipeline('mkdir -p -m 700 "$2" && zstd -d -q -c "$1" | tar -xf - -C "$2"', [archive, folder], options);

async function api(environment, route, { fetch = globalThis.fetch } = {}) {
  const response = await fetch(`${environment.GITHUB_API_URL || "https://api.github.com"}/repos/${environment.GITHUB_REPOSITORY}${route}`, {
    headers: {
      accept: "application/vnd.github+json",
      authorization: `Bearer ${environment.GH_TOKEN}`,
      "x-github-api-version": "2022-11-28",
    },
    signal: AbortSignal.timeout(LOOKUP_MS),
  });
  if (!response.ok) throw new Error(`GET ${route} answered ${response.status}`);
  return response.json();
}

const ID = /^[1-9]\d*$/;

/**
 * The week's newest copy whose name starts with `restoreKey`, as
 * { runId, artifactId, exact }, or null: from the newest scheduled run of this
 * workflow on main, other than this one, that keeps one. Nothing a run by
 * hand, a pull request or another workflow kept is used.
 */
export async function newestCopy(environment, { key, restoreKey, fetch = globalThis.fetch }) {
  const { workflow_runs: runs } = await api(environment, `/actions/workflows/${path.basename(WORKFLOW)}/runs?event=schedule&branch=main&per_page=${RUNS}`, { fetch });
  if (!Array.isArray(runs)) throw new Error("the run list answered without its runs");
  const ours = (run) =>
    ID.test(String(run?.id)) &&
    String(run.id) !== environment.GITHUB_RUN_ID &&
    run.event === "schedule" &&
    run.head_branch === "main" &&
    run.path === WORKFLOW &&
    run.repository?.full_name === environment.GITHUB_REPOSITORY &&
    run.head_repository?.full_name === environment.GITHUB_REPOSITORY;
  for (const run of runs.filter(ours)) {
    const { artifacts } = await api(environment, `/actions/runs/${run.id}/artifacts?per_page=100`, { fetch });
    if (!Array.isArray(artifacts)) throw new Error(`the artifacts of run ${run.id} answered without their list`);
    const copy = artifacts.find(
      (artifact) =>
        typeof artifact?.name === "string" &&
        artifact.name.startsWith(restoreKey) &&
        artifact.expired === false &&
        ID.test(String(artifact.id)) &&
        String(artifact.workflow_run?.id) === String(run.id),
    );
    if (copy) return { runId: String(run.id), artifactId: String(copy.id), exact: copy.name === key };
  }
  return null;
}

/** The line the part's summary gets. `saved` says whether the save step kept tonight's copy. */
export function reportLine({ state, jobStatus, saved }) {
  const used = state.used ?? "Not used: the cache step failed";
  const kept =
    state.save === true
      ? saved
        ? `Saved tonight's copy, ${mib(state.size)}`
        : "The save of tonight's copy did not finish"
      : (state.reason ?? (jobStatus === "success" ? "No copy saved: the cache step failed" : "No copy saved: the part did not run to its end"));
  return `**Build cache:** ${used}. ${kept}.`;
}

function output(values, environment) {
  if (!environment.GITHUB_OUTPUT) return;
  fs.appendFileSync(environment.GITHUB_OUTPUT, Object.entries(values).map(([name, value]) => `${name}=${value ?? ""}\n`).join(""));
}

const SUNDAY_LINE = "Not restored: the Sunday night run builds without the cache";
const NO_COPY_LINE = "Not used: no copy yet this week for this part, toolchain and workflow, so a clean build";

export async function run(
  command,
  part,
  { environment = process.env, now = new Date(), fetch = globalThis.fetch, cwd = repository, pack = packFolder, unpack = unpackArchive } = {},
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
      let copy = null;
      let used = SUNDAY_LINE;
      if (!cleanNight({ event: environment.GITHUB_EVENT_NAME, now })) {
        try {
          copy = await newestCopy(environment, { ...keys, fetch });
          // The step that takes the copy in says what it used.
          used = copy ? "Not used: the week's newest copy could not be downloaded, so a clean build" : NO_COPY_LINE;
        } catch (error) {
          used = `Not used: the week's copies could not be listed (${message(error)}), so a clean build`;
        }
      }
      record({ ...keys, used, exact: copy?.exact ?? false });
      output({ restore: copy !== null, key: keys.key, "run-id": copy?.runId, "artifact-id": copy?.artifactId }, environment);
    } catch (error) {
      record({ used: `Not used: the cache could not be planned (${message(error)})` });
      output({ restore: false }, environment);
    }
  } else if (command === "adopt") {
    // After the restore step: the copy it downloaded goes into the target. A
    // step that ends before it says what it used keeps this line.
    record({ used: "Not used: the downloaded copy could not be taken in, so a clean build" });
    try {
      await unpack(path.join(temp, DOWNLOAD, ARCHIVE), staging);
      try {
        moveContents(staging, leasedTarget(environment));
        record({ used: state.exact ? "Used the copy for these exact dependencies" : "Used the week's newest copy; cargo rebuilt what changed since" });
      } catch (error) {
        record({ used: `Used in part: the restored copy could not all be taken in (${message(error)})` });
      }
    } catch (error) {
      record({ used: `Not used: the week's newest copy could not be unpacked (${message(error)}), so a clean build` });
    }
    remove(path.join(temp, DOWNLOAD));
    remove(staging);
  } else if (command === "pack") {
    let decision;
    try {
      if (!state.key) throw new Error("the cache could not be planned");
      if (environment.GITHUB_EVENT_NAME !== "schedule") throw new Error("a run started by hand saves none");
      const target = leasedTarget(environment);
      prune(target, dependencyNames(trackedLockfiles(cwd).map(({ text }) => text)));
      remove(staging);
      moveContents(target, staging);
      // A part that stopped before cargo ran leaves only the target's tag.
      if (!holdsBuild(staging)) throw new Error("the part built none of its dependencies");
      const archive = path.join(temp, ARCHIVE);
      remove(archive);
      try {
        await pack(staging, archive);
      } catch (error) {
        throw new Error(`tonight's copy could not be packed (${message(error)})`);
      }
      decision = { save: true, size: fs.statSync(archive).size };
      // Room on the runner's disk for the upload.
      remove(staging);
    } catch (error) {
      decision = { save: false, reason: `No copy saved: ${message(error)}` };
    }
    record(decision);
    output({ save: decision.save }, environment);
  } else if (command === "report") {
    const line = reportLine({ state, jobStatus: environment.JOB_STATUS, saved: ID.test(environment.ARTIFACT_ID ?? "") });
    console.log(line);
    if (environment.GITHUB_STEP_SUMMARY) fs.appendFileSync(environment.GITHUB_STEP_SUMMARY, `\n${line}\n`);
  } else {
    throw new Error(`usage: full-verification-cache.mjs plan|adopt|pack|report <part>`);
  }
  return 0;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const [command, part] = process.argv.slice(2);
  process.exitCode = await run(command, part);
}
