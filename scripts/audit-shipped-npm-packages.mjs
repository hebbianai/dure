#!/usr/bin/env node
// Fails when a package that a pnpm tree ships has a published advisory of high
// or critical severity:
//
//   node scripts/audit-shipped-npm-packages.mjs <directory> [--ignore <GHSA id>]...
//
// `pnpm audit` takes exceptions only from settings, and then leaves them out of
// its report. Here they are arguments, so the CI job records each one per
// lockfile, next to its reason, as it does for cargo-audit, and a report that
// leaves one out is refused. Advisories below high are listed and never fail
// the check.
import { spawnSync } from "node:child_process";
import { resolve } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { pathToFileURL } from "node:url";

const BLOCKING_SEVERITIES = new Set(["high", "critical"]);
// The registry retires the endpoint that the repository's pnpm 10 asks. Only
// the audit runs this newer pnpm; drop it once the repository is on pnpm 11.
const AUDIT_PNPM = "pnpm@11.29.1";
// The report comes from the npm registry. One that does not answer says nothing
// about the packages, so it is asked again before the check fails, for about as
// long as an install in another job waits. pnpm's own retries are off and each
// attempt is bounded: three trees that all fail still end inside the CI job's
// limit, with this script's message.
const RETRY_DELAYS_MS = [15_000, 45_000];
const REQUEST_TIMEOUT_MS = 20_000;
const ATTEMPT_TIMEOUT_MS = 30_000;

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
    return report?.advisories &&
      report.metadata?.vulnerabilities &&
      report.metadata.totalDependencies > 0
      ? report
      : null;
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
  const severe = advisories.filter(({ severity }) => BLOCKING_SEVERITIES.has(severity));
  // pnpm counts what it found before its settings leave anything out.
  const { critical, high } = report.metadata.vulnerabilities;
  const found = critical + high;
  if (!(found <= severe.length)) {
    throw new Error(
      `pnpm found ${found} high or critical advisories and its settings let the report ` +
        `list ${severe.length}; record exceptions in the CI job instead`,
    );
  }
  const reported = new Set(advisories.map(({ id }) => id));
  const blocking = severe.filter(({ id }) => !ignored.has(id));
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
        timeout: ATTEMPT_TIMEOUT_MS,
      },
    );
    const report = parseReport(result.stdout);
    if (report) return report;
    const answer = [result.error?.message, result.stdout, result.stderr]
      .filter((text) => text?.trim())
      .join("\n")
      .slice(0, 800);
    const wait = RETRY_DELAYS_MS[attempt - 1];
    if (wait === undefined) {
      throw new Error(`no audit report for ${directory} after ${attempt} attempts: ${answer}`);
    }
    console.log(`No audit report, asking again in ${wait / 1_000} s: ${answer}`);
    await delay(wait);
  }
}

async function main() {
  const { directory, ignored } = parseArguments(process.argv.slice(2));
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
