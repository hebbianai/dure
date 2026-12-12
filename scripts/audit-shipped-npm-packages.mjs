#!/usr/bin/env node
// Fails when a package that a pnpm tree ships has a published advisory of high
// or critical severity:
//
//   node scripts/audit-shipped-npm-packages.mjs <directory> [--ignore <GHSA id>]...
//
// `pnpm audit` can fail on a severity but takes exceptions only from a tree's
// own settings. Here they are arguments, so the CI job records each one per
// lockfile, next to its reason, as it does for cargo-audit. Advisories below
// high are listed and never fail the check.
import { spawnSync } from "node:child_process";
import { resolve } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { pathToFileURL } from "node:url";

const BLOCKING_SEVERITIES = new Set(["high", "critical"]);
// The report comes from the npm registry. One that does not answer says nothing
// about the packages, so it is asked again before the check fails.
const ATTEMPTS = 3;

export function parseArguments(input) {
  const [directory, ...rest] = input;
  if (!directory || directory.startsWith("-")) {
    throw new Error("name the directory of one pnpm tree");
  }
  const ignored = new Set();
  for (let index = 0; index < rest.length; index += 2) {
    const id = rest[index + 1];
    if (rest[index] !== "--ignore" || !/^GHSA(-[a-z0-9]{4}){3}$/.test(id ?? "")) {
      throw new Error(`expected --ignore <GHSA id>, found: ${rest.slice(index).join(" ")}`);
    }
    ignored.add(id);
  }
  return { directory, ignored };
}

/** Null unless `output` is a whole audit report: an error answer also is JSON. */
export function parseReport(output) {
  try {
    const report = JSON.parse(output);
    return report?.advisories && report.metadata?.vulnerabilities ? report : null;
  } catch {
    return null;
  }
}

export function judgeAdvisories(report, ignored) {
  const advisories = Object.values(report.advisories).map((advisory) => ({
    id: advisory.github_advisory_id,
    severity: advisory.severity,
    line:
      `${advisory.severity} ${advisory.github_advisory_id} ` +
      `${advisory.module_name}@${[...new Set(advisory.findings.map(({ version }) => version))].join(", ")} ` +
      `(fixed in ${advisory.patched_versions}): ${advisory.title}\n` +
      `    through ${advisory.findings[0]?.paths[0] ?? "an unknown path"}`,
  }));
  const reported = new Set(advisories.map(({ id }) => id));
  const blocking = advisories.filter(
    ({ id, severity }) => BLOCKING_SEVERITIES.has(severity) && !ignored.has(id),
  );
  return {
    blocking,
    others: advisories.filter((advisory) => !blocking.includes(advisory)),
    unneeded: [...ignored].filter((id) => !reported.has(id)),
  };
}

async function readReport(directory) {
  for (let attempt = 1; ; attempt += 1) {
    const result = spawnSync(
      "corepack",
      ["pnpm", "--dir", directory, "audit", "--prod", "--json"],
      { encoding: "utf8", maxBuffer: 64 * 1024 * 1024 },
    );
    const report = parseReport(result.stdout);
    if (report) return report;
    const answer = (result.error?.message ?? (result.stderr || result.stdout)).trim().slice(0, 500);
    if (attempt === ATTEMPTS) {
      throw new Error(`no audit report for ${directory} after ${ATTEMPTS} attempts: ${answer}`);
    }
    console.log(`No audit report (attempt ${attempt} of ${ATTEMPTS}): ${answer}`);
    await delay(attempt * 5_000);
  }
}

async function main() {
  const { directory, ignored } = parseArguments(process.argv.slice(2));
  const { blocking, others, unneeded } = judgeAdvisories(await readReport(directory), ignored);
  for (const { id, line } of others) {
    console.log(ignored.has(id) ? `ignored: ${line}` : line);
  }
  for (const id of unneeded) console.log(`${id} is ignored but no longer reported`);
  for (const { line } of blocking) console.error(line);
  if (blocking.length > 0) {
    console.error(
      `${directory} ships packages with ${blocking.length} high or critical advisories. ` +
        "Update them, or record an exception with its reason in the CI job.",
    );
    process.exitCode = 1;
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  await main().catch((error) => {
    console.error(`npm audit: ${error.message}`);
    process.exitCode = 1;
  });
}
