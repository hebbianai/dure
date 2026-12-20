// Caches that only main's runs save (#1598). main's push runs skip the jobs
// that save them once the merge queue checked the commit, so a push to main
// runs a cache's job once more when main's copy no longer fits the commit.
//
// The Ghostty proof's and the Hmux runtime build's keys end in a hash this
// module computes from git's own copy of their inputs (cacheHashes), so the job
// that keeps a cache and the plan compute the same hash on any runner. Such a
// cache is stale while main has no copy whose key ends in that hash: a revert,
// or a change that leaves the hash as it was, needs no refill.
//
// The Rust caches of the shared protocol, the phone crate, the Windows compile
// check, the app core and the desktop app compute their keys themselves, also
// from the toolchain, which rust-toolchain.toml pins. A push refills one when the
// commits since main's last checked run change its key's files or its step's
// settings, or when main has no copy for one of its matrix jobs. A run whose key
// differs from the copy it restores first deletes the builds in it that are over
// a week old, so a copy that no push refills ends up saving nothing (#2866). A
// copy's age alone is no reason: a refill that finds its exact key restores it
// and saves nothing. A key change from outside those inputs, such as a variable
// the runner image sets, goes unseen until one of them changes; until then runs
// restore the older copy.
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import path from "node:path";
import { withoutLocalGitOverrides } from "./git-environment.mjs";

export const CACHE_WORKFLOW = ".github/workflows/public-repository.yml";

const git = (cwd, args) =>
  execFileSync("git", args, { cwd, encoding: "utf8", env: withoutLocalGitOverrides(), maxBuffer: 64 * 1024 * 1024 });
const digest = (text) => createHash("sha256").update(text).digest("hex").slice(0, 20);

/** git's entries (mode, object and path) for `paths` at `rev`, which every
 * checkout of that commit shares, whatever its line endings. */
export function treeEntries({ cwd, rev, paths }) {
  const listing = git(cwd, ["ls-tree", "-r", rev, "--", ...paths]);
  const listed = listing.split("\n").map((line) => line.split("\t")[1]).filter(Boolean);
  for (const input of paths)
    if (!listed.some((file) => file === input || file.startsWith(`${input}/`)))
      throw new Error(`main_cache_input_missing: ${input}`);
  return listing;
}

/** The Cargo.lock entries of packages from a registry or git. A release that
 * changes only the workspace's own versions leaves them as they were. */
export function externalLockEntries(lockText) {
  return lockText
    .split(/\n(?=\[\[package\]\]\n)/)
    .filter((entry) => /^source = /m.test(entry))
    .join("\n");
}

/** Each cache, and the plan key of the job that keeps it on main. */
export const MAIN_CACHES = Object.freeze([
  {
    name: "ghostty-proof",
    job: "runHmuxChecks",
    prefix: "hmux-ghostty-vt-proof-",
    hash: ({ cwd, rev }) =>
      digest(treeEntries({ cwd, rev, paths: ["scripts/ensure-ghostty-vt-proof.mjs", "hmux/crates/terminal-core-ghostty"] })),
  },
  {
    // The build's own crates rebuild anyway. A copy holds their dependencies,
    // built with the toolchain: a new dependency or toolchain needs a new copy.
    name: "hmux-runtime-build",
    job: "runDesktopChecks",
    prefix: "hmux-runtime-build-",
    hash: ({ cwd, rev }) =>
      digest(
        `${externalLockEntries(git(cwd, ["show", `${rev}:hmux/Cargo.lock`]))}\0` +
          treeEntries({ cwd, rev, paths: ["rust-toolchain.toml"] }),
      ),
  },
  { name: "hub-protocol", job: "runSharedProtocolChecks", rustCache: "hub-protocol" },
  { name: "mobile-rust", job: "runMobileRustChecks", rustCache: "mobile-rust" },
  { name: "windows-check", job: "runWindowsChecks", rustCache: "windows-check" },
  { name: "app-core", job: "runAppChecks", rustCache: "app-core" },
  { name: "desktop", job: "runDesktopChecks", rustCache: "desktop" },
]);

/** The hash each hashed cache's key ends in, for the commit `rev`. */
export function cacheHashes({ cwd, rev = "HEAD" }) {
  return Object.fromEntries(MAIN_CACHES.filter((cache) => cache.hash).map(({ name, hash }) => [name, hash({ cwd, rev })]));
}

/** Whether main has no copy of a hashed cache whose key ends in `hash`. Only
 * one runner type keeps each, so the system part of the key is not compared. */
export function hashedCacheStale({ caches, prefix, hash }) {
  return !caches.some((cache) => {
    const key = String(cache?.key ?? "");
    return key.startsWith(prefix) && key.endsWith(`-${hash}`);
  });
}

// `<family>`, or `<family>-${{ matrix.<axis> }}`: one cache for each of the job's
// matrix jobs.
const SHARED_KEY = /^\s*shared-key: ([\w-]+?)(?:-\$\{\{ matrix\.(\w+) \}\})?$/;

/** The key prefixes of the Rust cache step whose shared key is `<family>`, or
 * `<family>-${{ matrix.<axis> }}` with one prefix per value of that axis; the
 * files its key reads (the manifests and lockfiles of its workspaces, the
 * toolchain and the Cargo configuration); and the step's own lines, whose
 * settings name the key. */
export function rustCacheKey(workflowText, family) {
  const lines = workflowText.split("\n");
  const at = lines.findIndex((line) => SHARED_KEY.exec(line)?.[1] === family);
  if (at === -1) throw new Error(`main_cache_key_missing: ${family}`);
  const job = lines.slice(0, at).findLastIndex((line) => /^ {2}[\w-]+:$/.test(line));
  const axis = SHARED_KEY.exec(lines[at])[2];
  const listed = new RegExp(`^\\s*${axis}: \\[(.+)\\]$`);
  const values = axis ? lines.slice(job, at).map((line) => listed.exec(line)).find(Boolean)?.[1].split(",") : [];
  const workspaces = lines.slice(job, at).findLastIndex((line) => line.trim() === "workspaces: |");
  if (!values || workspaces === -1) throw new Error(`main_cache_key_missing: ${family}`);
  const indent = (line) => line.length - line.trimStart().length;
  // The block's lines are the ones indented under its key.
  const block = lines.slice(job + workspaces + 1, at);
  const blockEnd = block.findIndex((line) => indent(line) <= indent(lines[job + workspaces]));
  const folders = block.slice(0, blockEnd === -1 ? undefined : blockEnd).map((line) => line.trim());
  if (folders.length === 0 || folders.some((folder) => !/^[\w./-]+$/.test(folder)))
    throw new Error(`main_cache_input_unsupported: ${folders.join(" ")}`);
  const start = lines.slice(0, at).findLastIndex((line) => /^\s*- /.test(line));
  const end = lines.findIndex((line, index) => index > at && line.trim() !== "" && indent(line) <= indent(lines[start]));
  return {
    prefixes: axis ? values.map((value) => `v0-rust-${family}-${value.trim()}-`) : [`v0-rust-${family}-`],
    inputs: [
      ...folders.flatMap((folder) => [`${folder}/Cargo.toml`, `${folder}/Cargo.lock`]),
      "rust-toolchain.toml",
      ".cargo/config.toml",
    ],
    step: lines
      .slice(start, end === -1 ? undefined : end)
      .filter((line) => !line.trimStart().startsWith("#"))
      .join("\n"),
  };
}

/** Whether a Rust cache needs a refill: the checked range changed what its key
 * covers, or some prefix has no copy on main. */
export function rustCacheStale({ caches, prefixes, changed }) {
  return changed || prefixes.some((prefix) => !caches.some((cache) => String(cache?.key ?? "").startsWith(prefix)));
}

/** Reads main's caches; `api(route)` reads GitHub. `lastRun` is the commit of
 * main's newest checked push or dispatch run. Without it, every Rust cache's
 * inputs count as changed. A cache that can't be read is reported with its
 * error, and the others are still read. A hashed cache is then not refilled:
 * the next push looks again. A Rust cache is, because the next push's range
 * would no longer hold the change. */
export function readMainCaches({ cwd, head, lastRun, repository, api }) {
  const workflowText = readFileSync(path.join(cwd, CACHE_WORKFLOW), "utf8");
  const listing = (prefix, name) => {
    const caches = api(
      `repos/${repository}/actions/caches?key=${encodeURIComponent(prefix)}` +
        `&ref=${encodeURIComponent("refs/heads/main")}&sort=created_at&direction=desc&per_page=100`,
    )?.actions_caches;
    if (!Array.isArray(caches)) throw new Error(`main_cache_listing_invalid: ${name}`);
    return caches;
  };
  const earlierStep = (family) => {
    try {
      return rustCacheKey(git(cwd, ["show", `${lastRun}:${CACHE_WORKFLOW}`]), family).step;
    } catch {
      return null;
    }
  };
  return MAIN_CACHES.map(({ name, job, prefix, hash, rustCache }) => {
    try {
      if (hash) {
        const expected = hash({ cwd, rev: head });
        return { name, job, stale: hashedCacheStale({ caches: listing(prefix, name), prefix, hash: expected }), hash: expected };
      }
      const { prefixes, inputs, step } = rustCacheKey(workflowText, rustCache);
      const changed = lastRun
        ? git(cwd, ["diff", "--name-only", lastRun, head, "--", ...inputs]).trim() !== "" || earlierStep(rustCache) !== step
        : true;
      const caches = listing(`v0-rust-${rustCache}-`, name);
      return { name, job, stale: rustCacheStale({ caches, prefixes, changed }), changed };
    } catch (error) {
      return { name, job, stale: Boolean(rustCache), error: error.message };
    }
  });
}
