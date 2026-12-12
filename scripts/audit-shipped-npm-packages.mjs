#!/usr/bin/env node
// Fails when a package that a pnpm tree ships has a published advisory of high
// or critical severity:
//
//   node scripts/audit-shipped-npm-packages.mjs <directory> [--ignore <GHSA id>]...
//
// `pnpm audit` takes exceptions only from a tree's own settings, and then leaves
// them out of its report. Here they are arguments, so the CI job records each
// one per lockfile, next to its reason, as it does for cargo-audit, and a tree
// with such settings is refused. Advisories below high are listed and never
// fail the check.
import { spawnSync } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { pathToFileURL } from "node:url";

const BLOCKING_SEVERITIES = new Set(["high", "critical"]);
// The registry retires the endpoint that the repository's pnpm 10 asks. Only
// the audit runs this newer pnpm; drop it once the repository is on pnpm 11.
const AUDIT_PNPM = "pnpm@11.29.1";
// The report comes from the npm registry. One that does not answer says nothing
// about the packages, so it is asked again before the check fails. pnpm's own
// retries are off and each request is bounded: three trees that all fail still
// end well inside the CI job's limit, with this script's message.
const ATTEMPTS = 3;
const REQUEST_TIMEOUT_MS = 20_000;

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
    return report?.advisories && report.metadata?.totalDependencies > 0 ? report : null;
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

/** The settings file of `directory` that hides advisories, if one does. */
export function hidingSettings(directory) {
  return ["pnpm-workspace.yaml", "package.json", ".npmrc"]
    .map((name) => join(directory, name))
    .find(
      (file) =>
        existsSync(file) && /\baudit-?config\b/iu.test(readFileSync(file, "utf8")),
    );
}

async function readReport(directory) {
  for (let attempt = 1; ; attempt += 1) {
    const result = spawnSync(
      "corepack",
      [AUDIT_PNPM, "--dir", directory, "audit", "--prod", "--json"],
      {
        encoding: "utf8",
        env: {
          ...process.env,
          // The tree names the repository's own pnpm version.
          pnpm_config_pm_on_fail: "ignore",
          pnpm_config_fetch_retries: "0",
          pnpm_config_fetch_timeout: String(REQUEST_TIMEOUT_MS),
        },
        maxBuffer: 64 * 1024 * 1024,
        timeout: 3 * REQUEST_TIMEOUT_MS,
      },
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
  const hiding = hidingSettings(directory);
  if (hiding) {
    throw new Error(`${hiding} hides advisories; record exceptions in the CI job instead`);
  }
  const report = await readReport(directory);
  const { blocking, others, unneeded } = judgeAdvisories(report, ignored);
  console.log(
    `${directory}: ${report.metadata.totalDependencies} packages, ${blocking.length + others.length} advisories`,
  );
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
