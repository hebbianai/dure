// Caches that only main's runs save (#1598). main's push runs skip the jobs
// that save them once the merge queue checked the commit, so a push to main
// runs a cache's job once more when main has no copy of it newer than the last
// change to the files its key hashes. Each cache's key prefixes and inputs are
// read from the workflow's own steps, so the two can't drift.
import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import path from "node:path";

export const CACHE_WORKFLOW = ".github/workflows/public-repository.yml";

/** The literal key prefix and the hashFiles inputs of the cache steps whose key
 * starts with `family`. Every such step must name the same ones. */
export function hashedCacheKey(workflowText, family) {
  const pattern = new RegExp(`^\\s*key: (${family}[\\w.-]*?)\\$\\{\\{[^\\n]*?hashFiles\\(([^)]*)\\)`, "gm");
  const keys = [...workflowText.matchAll(pattern)].map(([, prefix, inputs]) => ({
    prefixes: [prefix],
    inputs: inputs.split(",").map((input) => input.trim().replace(/^'(.*)'$/, "$1")),
  }));
  if (keys.length === 0) throw new Error(`main_cache_key_missing: ${family}`);
  if (new Set(keys.map((key) => JSON.stringify(key))).size !== 1) throw new Error(`main_cache_keys_differ: ${family}`);
  for (const input of keys[0].inputs)
    if (!/^[\w./-]+?(\/\*\*)?$/.test(input) || /\*/.test(input.replace(/\/\*\*$/, "")))
      throw new Error(`main_cache_input_unsupported: ${input}`);
  return keys[0];
}

/** The key prefixes and inputs of the Rust cache step whose shared key is
 * `<family>-${{ matrix.os }}`: one prefix per matrix OS, and the manifests and
 * lockfiles of its workspaces with the pinned toolchain, which its key hashes. */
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
    inputs: [...folders.flatMap((folder) => [`${folder}/Cargo.toml`, `${folder}/Cargo.lock`]), "rust-toolchain.toml"],
  };
}

/** Each cache, and the plan key of the job that saves it on main. */
export const MAIN_CACHES = Object.freeze([
  { name: "ghostty-proof", job: "runHmuxChecks", read: (text) => hashedCacheKey(text, "hmux-ghostty-vt-proof-") },
  { name: "hmux-runtime-build", job: "runDesktopChecks", read: (text) => hashedCacheKey(text, "hmux-runtime-build-") },
  { name: "hub-protocol", job: "runSharedProtocolChecks", read: (text) => rustCacheKey(text, "hub-protocol") },
]);

/** Git pathspecs for a key's inputs: a file, or a folder for `folder/**`. */
export function cachePathspecs(inputs) {
  return inputs.map((input) => input.replace(/\/\*\*$/, ""));
}

/** Whether some prefix has no cache on main newer than the last change to the
 * key's inputs. */
export function mainCacheStale({ caches, prefixes, lastChange }) {
  return prefixes.some((prefix) => {
    const newest = caches
      .filter((cache) => String(cache?.key ?? "").startsWith(prefix))
      .map((cache) => Date.parse(cache?.created_at))
      .filter(Number.isFinite)
      .reduce((latest, time) => Math.max(latest, time), Number.NEGATIVE_INFINITY);
    return !(newest >= Date.parse(lastChange));
  });
}

/** The longest prefix every prefix starts with, to list them in one request. */
function commonPrefix(prefixes) {
  return prefixes.reduce((common, prefix) => {
    let length = 0;
    while (length < common.length && common[length] === prefix[length]) length += 1;
    return common.slice(0, length);
  });
}

/** Reads the workflow, git history and main's caches; `api(route)` reads GitHub. */
export function readMainCaches({ cwd, head, repository, api }) {
  const workflowText = readFileSync(path.join(cwd, CACHE_WORKFLOW), "utf8");
  return MAIN_CACHES.map(({ name, job, read }) => {
    const { prefixes, inputs } = read(workflowText);
    const lastChange = execFileSync("git", ["log", "-1", "--format=%cI", head, "--", ...cachePathspecs(inputs)], {
      cwd,
      encoding: "utf8",
    }).trim();
    if (!lastChange) throw new Error(`main_cache_inputs_have_no_history: ${name}`);
    const caches = api(
      `repos/${repository}/actions/caches?key=${encodeURIComponent(commonPrefix(prefixes))}&ref=${encodeURIComponent("refs/heads/main")}&per_page=100`,
    ).actions_caches;
    if (!Array.isArray(caches)) throw new Error(`main_cache_listing_invalid: ${name}`);
    return { name, job, stale: mainCacheStale({ caches, prefixes, lastChange }), lastChange, inputs, prefixes };
  });
}
