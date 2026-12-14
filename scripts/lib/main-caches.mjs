// Caches that only main's runs save (#1598). main's push runs skip the jobs
// that save them once the merge queue checked the commit, so a push to main
// runs a cache's job once more when main's copy no longer fits the commit.
//
// The Ghostty proof's and the Hmux runtime build's keys end in a hash this
// module computes from git's own copy of their inputs (cacheHashes), so the job
// that keeps a cache and the plan name the same key on any runner. Such a cache
// is stale while main has no copy with exactly that key: a revert, or a change
// that leaves the key as it was, needs no refill.
//
// The shared protocol's Rust cache computes its key itself. A push refills it
// when the commits since main's last checked run change a file that key reads,
// or when main has no copy for one of its systems.
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import path from "node:path";

export const CACHE_WORKFLOW = ".github/workflows/public-repository.yml";

const git = (cwd, args) => execFileSync("git", args, { cwd, encoding: "utf8", maxBuffer: 64 * 1024 * 1024 });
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
    // The build's own crates rebuild anyway; their dependencies and the
    // toolchain decide what a copy holds.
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
]);

/** The hash each hashed cache's key ends in, for the commit `rev`. */
export function cacheHashes({ cwd, rev = "HEAD" }) {
  return Object.fromEntries(MAIN_CACHES.filter((cache) => cache.hash).map(({ name, hash }) => [name, hash({ cwd, rev })]));
}

/** Whether main has no copy of a hashed cache whose key ends in `hash`. */
export function hashedCacheStale({ caches, prefix, hash }) {
  return !caches.some((cache) => {
    const key = String(cache?.key ?? "");
    return key.startsWith(prefix) && key.endsWith(`-${hash}`);
  });
}

/** The key prefixes of the Rust cache step whose shared key is
 * `<family>-${{ matrix.os }}`, one per matrix OS, and the files its key reads:
 * the manifests and lockfiles of its workspaces, the toolchain and Cargo
 * configuration, and the workflow, whose environment and step settings it also
 * hashes. */
export function rustCacheKey(workflowText, family) {
  const lines = workflowText.split("\n");
  const at = lines.findIndex((line) => line.trim() === `shared-key: ${family}-\${{ matrix.os }}`);
  if (at === -1) throw new Error(`main_cache_key_missing: ${family}`);
  const job = lines.slice(0, at).findLastIndex((line) => /^ {2}[\w-]+:$/.test(line));
  const os = lines.slice(job, at).map((line) => /^\s*os: \[(.+)\]$/.exec(line)).find(Boolean);
  const workspaces = lines.slice(job, at).findLastIndex((line) => line.trim() === "workspaces: |");
  if (!os || workspaces === -1) throw new Error(`main_cache_key_missing: ${family}`);
  const folders = lines.slice(job + workspaces + 1, at).map((line) => line.trim());
  if (folders.length === 0 || folders.some((folder) => !/^[\w./-]+$/.test(folder)))
    throw new Error(`main_cache_input_unsupported: ${folders.join(" ")}`);
  return {
    prefixes: os[1].split(",").map((name) => `v0-rust-${family}-${name.trim()}-`),
    inputs: [
      ...folders.flatMap((folder) => [`${folder}/Cargo.toml`, `${folder}/Cargo.lock`]),
      "rust-toolchain.toml",
      ".cargo/config.toml",
      CACHE_WORKFLOW,
    ],
  };
}

/** Whether a Rust cache needs a refill: the checked range changed what its key
 * reads, or some prefix has no copy on main. */
export function rustCacheStale({ caches, prefixes, changed }) {
  return changed || prefixes.some((prefix) => !caches.some((cache) => String(cache?.key ?? "").startsWith(prefix)));
}

/** Reads main's caches; `api(route)` reads GitHub. `lastRun` is the commit of
 * main's newest checked push or dispatch run. Without it, every Rust cache's
 * inputs count as changed. A cache that can't be read is reported with its
 * error and not refilled; the others still are. */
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
  return MAIN_CACHES.map(({ name, job, prefix, hash, rustCache }) => {
    try {
      if (hash) {
        const expected = hash({ cwd, rev: head });
        return { name, job, stale: hashedCacheStale({ caches: listing(prefix, name), prefix, hash: expected }), hash: expected };
      }
      const { prefixes, inputs } = rustCacheKey(workflowText, rustCache);
      const changed = lastRun
        ? git(cwd, ["diff", "--name-only", lastRun, head, "--", ...inputs]).trim() !== ""
        : true;
      return { name, job, stale: rustCacheStale({ caches: listing(`v0-rust-${rustCache}-`, name), prefixes, changed }), changed };
    } catch (error) {
      return { name, job, stale: false, error: error.message };
    }
  });
}
