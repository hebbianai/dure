#!/usr/bin/env node
// Compares each store's list of steps with the list on the main a change
// merges into (lib/store-steps.mjs, #2774): refuses a change to a step that is
// on main and a new step that is not numbered next, and says for each new
// step whether it is additive or needs the lead.
//
// Public CI names the commit in DURE_STORE_STEPS_BASE: on a pull request the
// main it merges into, in the merge queue the entry ahead of it (or main), so
// the second of two changes that take the same number is refused there. An
// empty value means the run has no base, and only the change's own numbering
// is checked. Unset, as in a contributor's checkout, the base is the fetched
// upstream main.
import { spawnSync } from "node:child_process";
import { appendFileSync, readFileSync } from "node:fs";
import path from "node:path";
import process from "node:process";
import { withoutLocalGitOverrides } from "./lib/git-environment.mjs";
import {
  compareStoreSteps,
  parseStoreSteps,
  STORES,
  storeReport,
  storeSummary,
  writeCommand,
} from "./lib/store-steps.mjs";
import { upstreamMainRef } from "./lib/upstream-main.mjs";

const BASE_VARIABLE = "DURE_STORE_STEPS_BASE";
const FULL_SHA = /^[0-9a-f]{40}$/i;
// A ref reaches Git after --end-of-options, and still may not look like an
// option or carry whitespace or control characters.
const UNSAFE_REF = /^-|[\0-\x20\x7f]/;

function git(root, args) {
  const result = spawnSync("git", args, { cwd: root, encoding: "utf8", env: withoutLocalGitOverrides() });
  if (result.status !== 0) {
    throw new Error(`git ${args[0]} failed: ${result.stderr?.trim() || result.error?.message || `exit ${result.status}`}`);
  }
  return result.stdout;
}

/** The commit to compare with: `{ sha, from }`, or `{ sha: null, reason }`. */
export function resolveBase(root, environment = process.env) {
  let value = environment[BASE_VARIABLE];
  let from = BASE_VARIABLE;
  if (value === undefined) {
    value = upstreamMainRef(root, { environment });
    if (!value) return { sha: null, reason: "no fetched upstream main" };
    from = value;
  }
  if (value === "" || /^0+$/.test(value)) return { sha: null, reason: `${BASE_VARIABLE} names no base` };
  if (UNSAFE_REF.test(value)) throw new Error(`${BASE_VARIABLE} is not a commit SHA or ref`);
  const sha = git(root, ["rev-parse", "--verify", "--end-of-options", `${value}^{commit}`]).trim();
  if (!FULL_SHA.test(sha)) throw new Error(`${from} did not resolve to a commit`);
  return { sha: sha.toLowerCase(), from };
}

// A store's list at a commit, or null when the commit has none.
function listAt(root, sha, file) {
  if (git(root, ["ls-tree", "--name-only", sha, "--", `:(literal)${file}`]).trim() === "") return null;
  return git(root, ["show", `${sha}:${file}`]);
}

export function checkStores(root, base) {
  return STORES.map((store) => {
    let text;
    try {
      text = readFileSync(path.join(root, store.steps), "utf8");
    } catch (error) {
      if (error.code !== "ENOENT") throw error;
      return { store, result: null, missing: true };
    }
    const kept = base.sha ? listAt(root, base.sha, store.steps) : null;
    const result = compareStoreSteps({ base: kept === null ? null : parseStoreSteps(kept), head: parseStoreSteps(text) });
    return { store, result, compared: kept !== null };
  });
}

function main() {
  const root = process.cwd();
  const base = resolveBase(root);
  console.log(
    base.sha
      ? `Store steps are compared with main at ${base.sha.slice(0, 12)} (${base.from}).`
      : `Store steps are not compared with main: ${base.reason}.`,
  );
  const summary = ["## Store steps", ""];
  let refused = false;
  for (const { store, result, missing, compared } of checkStores(root, base)) {
    console.log("");
    if (missing) {
      refused = true;
      console.log(`${store.name}: ${store.steps} is missing. The store's tests write it: ${writeCommand(store)}`);
      summary.push(`- **Refused:** ${store.steps} is missing.`, "");
      continue;
    }
    if (base.sha && !compared) console.log(`${store.name}: main has no list of steps yet, so nothing on main is compared.`);
    for (const line of storeReport(store, result, compared)) console.log(line);
    summary.push(...storeSummary(store, result, compared));
    refused ||= result.problems.length > 0;
  }
  if (process.env.GITHUB_STEP_SUMMARY) appendFileSync(process.env.GITHUB_STEP_SUMMARY, `${summary.join("\n")}\n`);
  console.log("");
  if (refused) {
    console.error("Store steps check failed.");
    process.exitCode = 1;
  } else {
    console.log("Store steps check passed.");
  }
}

if (import.meta.main) {
  try {
    main();
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    process.exitCode = 1;
  }
}
