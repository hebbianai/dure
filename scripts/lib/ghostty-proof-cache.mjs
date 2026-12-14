// main's cache of the finished Ghostty VT proof (#1758). Only main's runs of the
// Hmux and desktop jobs save it, and main's push runs skip those jobs when the
// merge queue already checked the commit. So a push to main whose cache key has
// no cache yet runs the Hmux job once more, to fill it (#1598). The key and its
// inputs are read from the workflow's own cache steps, so the two can't drift.
import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import path from "node:path";

export const CACHE_WORKFLOW = ".github/workflows/public-repository.yml";
const KEY = /^\s*key: (hmux-ghostty-vt-proof-[\w.-]*?)\$\{\{[^\n]*?hashFiles\(([^)]*)\)/gm;

/** The cache key's literal prefix and the hashFiles inputs, from the workflow's
 * cache steps. Every step must name the same ones. */
export function ghosttyProofCacheKey(workflowText) {
  const keys = [...workflowText.matchAll(KEY)].map(([, prefix, inputs]) => ({
    prefix,
    inputs: inputs.split(",").map((input) => input.trim().replace(/^'(.*)'$/, "$1")),
  }));
  if (keys.length === 0) throw new Error("ghostty_proof_cache_key_missing");
  if (new Set(keys.map((key) => JSON.stringify(key))).size !== 1) throw new Error("ghostty_proof_cache_keys_differ");
  for (const input of keys[0].inputs)
    if (!/^[\w./-]+?(\/\*\*)?$/.test(input) || /\*/.test(input.replace(/\/\*\*$/, "")))
      throw new Error(`ghostty_proof_cache_input_unsupported: ${input}`);
  return keys[0];
}

/** Git pathspecs for the key's inputs: a file, or a folder for `folder/**`. */
export function ghosttyProofCachePathspecs(inputs) {
  return inputs.map((input) => input.replace(/\/\*\*$/, ""));
}

/** Whether no cache on main is newer than the last change to the key's inputs. */
export function ghosttyProofCacheStale({ caches, lastChange }) {
  const newest = caches
    .map((cache) => Date.parse(cache?.created_at))
    .filter(Number.isFinite)
    .reduce((latest, time) => Math.max(latest, time), Number.NEGATIVE_INFINITY);
  return !(newest >= Date.parse(lastChange));
}

/** Reads the workflow, git history and main's caches; `api(route)` reads GitHub. */
export function readGhosttyProofCacheStale({ cwd, head, repository, api }) {
  const { prefix, inputs } = ghosttyProofCacheKey(readFileSync(path.join(cwd, CACHE_WORKFLOW), "utf8"));
  const lastChange = execFileSync("git", ["log", "-1", "--format=%cI", head, "--", ...ghosttyProofCachePathspecs(inputs)], {
    cwd,
    encoding: "utf8",
  }).trim();
  if (!lastChange) throw new Error("ghostty_proof_cache_inputs_have_no_history");
  const caches = api(
    `repos/${repository}/actions/caches?key=${encodeURIComponent(prefix)}&ref=${encodeURIComponent("refs/heads/main")}&per_page=100`,
  ).actions_caches;
  if (!Array.isArray(caches)) throw new Error("ghostty_proof_cache_listing_invalid");
  return { stale: ghosttyProofCacheStale({ caches, lastChange }), lastChange, inputs, prefix };
}
