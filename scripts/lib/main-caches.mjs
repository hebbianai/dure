// Caches that only main's runs save (#1598). main's push runs skip the jobs
// that save them once the merge queue checked the commit, so a push to main
// runs a cache's job once more when main's copy no longer fits the commit.
//
// The Ghostty proof's and the Hmux runtime build's keys end in a hash this
// module computes from git's own copy of their inputs (cacheHashes), so the job
// that keeps a cache and the plan compute the same hash on any runner. Such a
// cache is stale while main has no copy whose key ends in that hash: a change
// that leaves the hash as it was needs no refill, nor does a revert while main
// still has the older copy.
//
// The Rust caches of the shared protocol, the phone crate, the Windows compile
// check, the lints on Linux, the app core and the desktop app compute their keys
// themselves, also from the toolchain, which rust-toolchain.toml pins. A push
// refills one when the commits since main's last checked run change what its key
// reads or its step's settings, or when main has no copy for one of its systems. A
// new version of the repository's own crates changes no key, so it refills
// nothing. A run whose key differs from the copy it restores first deletes the
// builds in it that are over a week old, so a copy that no push refills ends up
// saving nothing (#2866). A copy's age alone is no reason: a refill that finds its
// exact key restores it and saves nothing. A key change from outside those inputs,
// such as a variable the runner image sets, goes unseen until one of them changes;
// until then runs restore the older copy.
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import path from "node:path";
import { withoutLocalGitOverrides } from "./git-environment.mjs";
import { replaceVersion } from "./release-version.mjs";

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
  { name: "linux-lints", job: "runLinuxLints", rustCache: "linux-lints" },
  { name: "app-core", job: "runAppTests", rustCache: "app-core" },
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

const SHARED_KEY = /^\s*shared-key: ([\w-]+?)(-\$\{\{ matrix\.os \}\})?$/;

/** The key prefixes of the Rust cache step whose shared key is `<family>`, or
 * `<family>-${{ matrix.os }}` with one prefix per matrix OS; the paths that hold
 * what its key reads (its workspaces, the toolchain and the Cargo
 * configuration); and the step's own lines, whose settings name the key. */
export function rustCacheKey(workflowText, family) {
  const lines = workflowText.split("\n");
  const at = lines.findIndex((line) => SHARED_KEY.exec(line)?.[1] === family);
  if (at === -1) throw new Error(`main_cache_key_missing: ${family}`);
  const job = lines.slice(0, at).findLastIndex((line) => /^ {2}[\w-]+:$/.test(line));
  const perSystem = Boolean(SHARED_KEY.exec(lines[at])[2]);
  const os = lines.slice(job, at).map((line) => /^\s*os: \[(.+)\]$/.exec(line)).find(Boolean);
  const workspaces = lines.slice(job, at).findLastIndex((line) => line.trim() === "workspaces: |");
  if ((perSystem && !os) || workspaces === -1) throw new Error(`main_cache_key_missing: ${family}`);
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
    prefixes: perSystem ? os[1].split(",").map((name) => `v0-rust-${family}-${name.trim()}-`) : [`v0-rust-${family}-`],
    inputs: [...folders, "rust-toolchain.toml", ".cargo/config.toml"],
    step: lines
      .slice(start, end === -1 ? undefined : end)
      .filter((line) => !line.trimStart().startsWith("#"))
      .join("\n"),
  };
}

/** What a Rust cache's key reads of one of its files at `rev`: a lockfile's
 * packages from a registry or git, a manifest without its package's version and
 * its comments, and the whole text of any other file. */
function keyText({ cwd, rev, file }) {
  let text;
  try {
    text = git(cwd, ["show", `${rev}:${file}`]);
  } catch {
    return `not in ${rev}`;
  }
  if (file.endsWith("Cargo.lock")) return externalLockEntries(text);
  if (!file.endsWith("Cargo.toml")) return text;
  const settings = text.replace(/^\s*#.*\n/gm, "");
  return /^\[package\]$/m.test(settings) ? replaceVersion({ path: file, kind: "cargo-package" }, settings, "0.0.0") : settings;
}

/** Whether a commit from `from` to `to` changes what a Rust cache's key reads of
 * its inputs: the manifests of every crate in its workspaces, their lockfiles, the
 * toolchain and the Cargo configuration. Each commit counts, also when a later
 * one takes its change back: a run between them may have saved a copy with its
 * key, and the cleanup then removed the one that fits again. */
export function rustInputsChanged({ cwd, from, to, inputs }) {
  const isInput = (file) =>
    inputs.includes(file) ||
    // No workspace has a vendored crate as a member, so no key reads its manifest.
    (file.endsWith("/Cargo.toml") && !file.includes("/vendor/")) ||
    inputs.some((folder) => file === `${folder}/Cargo.lock`);
  const commits = git(cwd, ["rev-list", "--first-parent", `${from}..${to}`, "--", ...inputs]).split("\n").filter(Boolean);
  return commits.some((commit) =>
    git(cwd, ["diff", "--name-only", `${commit}^1`, commit, "--", ...inputs])
      .split("\n")
      .filter(isInput)
      .some((file) => keyText({ cwd, rev: `${commit}^1`, file }) !== keyText({ cwd, rev: commit, file })),
  );
}

/** Whether a Rust cache needs a refill: the checked range changed what its key
 * covers, or some prefix has no copy on main. */
export function rustCacheStale({ caches, prefixes, changed }) {
  // The system follows the prefix: `app-core-` also starts the name of `app-core-lints`.
  const fits = (key, prefix) => key.startsWith(prefix) && /^(?:Linux|Darwin|Windows_NT)-/.test(key.slice(prefix.length));
  return changed || prefixes.some((prefix) => !caches.some((cache) => fits(String(cache?.key ?? ""), prefix)));
}

/** Main's copies, newest first: one on a further page is older than all of them. */
function listMainCaches({ api, repository }) {
  const caches = api(
    `repos/${repository}/actions/caches?ref=${encodeURIComponent("refs/heads/main")}&sort=created_at&direction=desc&per_page=100`,
  )?.actions_caches;
  if (!Array.isArray(caches)) throw new Error("main_cache_listing_invalid");
  return caches;
}

/** Reads main's caches; `api(route)` reads GitHub. `lastRun` is the commit of
 * main's newest checked push or dispatch run. Without it, every Rust cache's
 * inputs count as changed. A cache that can't be read is reported with its
 * error, and the others are still read. A hashed cache is then not refilled:
 * the next push looks again. A Rust cache is, because the next push's range
 * would no longer hold the change. */
export function readMainCaches({ cwd, head, lastRun, repository, api }) {
  const workflowText = readFileSync(path.join(cwd, CACHE_WORKFLOW), "utf8");
  // Read once for all of them, so that a GitHub that hangs holds the run only once.
  let listed;
  try {
    const caches = listMainCaches({ api, repository });
    listed = (prefix) => caches.filter((cache) => String(cache?.key ?? "").startsWith(prefix));
  } catch (error) {
    listed = () => {
      throw error;
    };
  }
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
        return { name, job, stale: hashedCacheStale({ caches: listed(prefix), prefix, hash: expected }), hash: expected };
      }
      const { prefixes, inputs, step } = rustCacheKey(workflowText, rustCache);
      const changed = lastRun
        ? rustInputsChanged({ cwd, from: lastRun, to: head, inputs }) || earlierStep(rustCache) !== step
        : true;
      const caches = listed(`v0-rust-${rustCache}-`);
      return { name, job, stale: rustCacheStale({ caches, prefixes, changed }), changed };
    } catch (error) {
      return { name, job, stale: Boolean(rustCache), error: error.message };
    }
  });
}

/** The copies of main's caches that a newer copy of the same cache replaced. A
 * key ends in its hashes, and what comes before them names the cache: its job
 * and its system. Runs restore the copy whose key fits, else the newest one. The
 * one they read last therefore stays too: after a revert, main's key is an older
 * copy's again. */
export function replacedCopies(caches) {
  const cacheOf = ({ key }) => key.replace(/(-[0-9a-f]{8,64})+$/, "");
  const newestFirst = caches.toSorted((a, b) => Date.parse(b.created_at) - Date.parse(a.created_at));
  const kept = new Set(
    Object.values(Object.groupBy(newestFirst, cacheOf)).flatMap((copies) => [
      copies[0],
      copies.reduce((last, copy) => (Date.parse(copy.last_accessed_at) > Date.parse(last.last_accessed_at) ? copy : last)),
    ]),
  );
  return newestFirst.filter((copy) => !kept.has(copy));
}

/** Removes the replaced copies through `remove(id)`, so that they don't push the
 * ones in use out of GitHub's room for a repository's caches. Returns the step
 * summary and how many copies could not be removed; one failure does not stop
 * the others. */
export function removeReplacedCopies({ api, remove, repository }) {
  const caches = listMainCaches({ api, repository });
  const gigabytes = (copies) => `${(copies.reduce((total, { size_in_bytes: size }) => total + size, 0) / 1e9).toFixed(2)} GB`;
  const lines = ["### Main's caches", ""];
  const removed = new Set();
  const replaced = replacedCopies(caches);
  for (const copy of replaced) {
    try {
      remove(copy.id);
      removed.add(copy);
      lines.push(`- Removed \`${copy.key}\` (${gigabytes([copy])}): a newer copy replaced it.`);
    } catch (error) {
      lines.push(`- Could not remove \`${copy.key}\`: ${error.message}`);
    }
  }
  const kept = caches.filter((copy) => !removed.has(copy));
  lines.push(`${removed.size > 0 ? "\n" : ""}Main keeps ${kept.length} copies, ${gigabytes(kept)}.`);
  return { summary: `${lines.join("\n")}\n`, failures: replaced.length - removed.size };
}
