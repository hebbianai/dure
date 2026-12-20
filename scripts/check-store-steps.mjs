#!/usr/bin/env node
// Compares each store's list of steps with the list on the main a change
// merges into (lib/store-steps.mjs, #2774): refuses a change to a step that is
// on main, or to its sample rows, and a new step that is not numbered next,
// and says for each new step whether it is additive or needs the lead.
//
// Public CI names the commit in DURE_STORE_STEPS_BASE: on a pull request the
// main it merges into, in the merge queue the entry ahead of it (or main). An
// empty value means the run has no base, and only the change's own numbering
// is checked. Unset, as in a contributor's checkout, the base is the fetched
// upstream main's tip, so a branch behind main is told to merge it.
import { spawnSync } from "node:child_process";
import { appendFileSync, readFileSync } from "node:fs";
import path from "node:path";
import process from "node:process";
import { resolveComparisonBase } from "./lib/comparison-base.mjs";
import { withoutLocalGitOverrides } from "./lib/git-environment.mjs";
import {
  compareStoreRows,
  compareStoreSteps,
  newestVersion,
  parseStoreRows,
  parseStoreSteps,
  STORES,
  storeReport,
  storeSummary,
  WRITE_COMMAND,
} from "./lib/store-steps.mjs";
import { upstreamMainTip } from "./lib/upstream-main.mjs";

const BASE_VARIABLE = "DURE_STORE_STEPS_BASE";

function git(root, args) {
  const result = spawnSync("git", args, { cwd: root, encoding: "utf8", env: withoutLocalGitOverrides() });
  if (result.status !== 0) {
    throw new Error(`git ${args[0]} failed: ${result.stderr?.trim() || result.error?.message || `exit ${result.status}`}`);
  }
  return result.stdout;
}

/** The commit to compare with: `{ sha, from }`, or `{ sha: null, reason }`. */
export function resolveBase(root, environment = process.env) {
  const value = environment[BASE_VARIABLE];
  if (value !== undefined) return resolveComparisonBase(root, { variable: BASE_VARIABLE, value, check: "store steps" });
  const tip = upstreamMainTip(root, { environment });
  return tip.sha ? { sha: tip.sha, from: tip.ref } : { sha: null, reason: `${tip.reason}; set ${BASE_VARIABLE} to compare` };
}

// A store's list at a commit, or null when the commit has none.
function listAt(root, sha, file) {
  if (git(root, ["ls-tree", "--name-only", sha, "--", `:(literal)${file}`]).trim() === "") return null;
  return git(root, ["show", `${sha}:${file}`]);
}

// A file of the checkout, or null when it has none.
function readOptional(root, file) {
  try {
    return readFileSync(path.join(root, file), "utf8");
  } catch (error) {
    if (error.code !== "ENOENT") throw error;
    return null;
  }
}

export function checkStores(root, base) {
  return STORES.map((store) => {
    const text = readOptional(root, store.steps);
    if (text === null) return { store, result: null, missing: true };
    const kept = base.sha ? listAt(root, base.sha, store.steps) : null;
    const main = kept === null ? null : parseStoreSteps(kept);
    const result = compareStoreSteps({ base: main, head: parseStoreSteps(text) });
    const keptRows = main && listAt(root, base.sha, store.rows);
    const rows = readOptional(root, store.rows);
    result.problems.push(
      ...compareStoreRows({
        base: keptRows ? parseStoreRows(keptRows) : null,
        head: rows === null ? null : parseStoreRows(rows),
        newest: main ? newestVersion(main) : 0,
      }),
    );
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
      console.log(`${store.name}: ${store.steps} is missing. The store's tests write it: ${WRITE_COMMAND}`);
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
