// The comment of the account-switch acceptance release check (#2675) on its
// issue, from this run's report folder and the last run's: printed when a line
// changed, when this run has no table, or on the first run; nothing otherwise.
//
// Usage: node scripts/qa/account-switch-acceptance-report.mjs <this run's folder> <last run's folder>
//   Each folder holds what account-switch-acceptance-container.sh wrote to its
//   runs folder: results.json, and installed.json once npm installed the
//   providers. A last run's folder that doesn't exist means there was none.
// Reads RELEASE (the tag tested), RELEASE_RUN (the Release run's ID), ENDED
// (the case job's result) and RUN_URL.
// Reads the files as data (scripts/qa/lib/switch-acceptance-report.mjs).
import fs from "node:fs";
import path from "node:path";
import { providerVersions, readTable, reportComment } from "./lib/switch-acceptance-report.mjs";

/** The parsed JSON file, or null when it is missing or not JSON. */
function readJson(file) {
  try {
    return JSON.parse(fs.readFileSync(file, "utf8"));
  } catch {
    return null;
  }
}

const [currentFolder, previousFolder] = process.argv.slice(2);
if (!currentFolder || !previousFolder) {
  throw new Error("usage: node scripts/qa/account-switch-acceptance-report.mjs <this run's folder> <last run's folder>");
}
const results = readJson(path.join(currentFolder, "results.json"));
const text = reportComment({
  release: process.env.RELEASE, releaseRun: process.env.RELEASE_RUN, ended: process.env.ENDED, runUrl: process.env.RUN_URL,
  current: readTable(results),
  previous: fs.existsSync(previousFolder) ? readTable(readJson(path.join(previousFolder, "results.json"))) : undefined,
  providers: providerVersions(results, readJson(path.join(currentFolder, "installed.json"))),
});
if (text) process.stdout.write(text);
