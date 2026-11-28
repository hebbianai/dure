#!/usr/bin/env node
import fs from "node:fs";
import { pathToFileURL } from "node:url";
import { parseArgs } from "node:util";
import {
  RELEASE_HOST_LEASE_ENV,
  holdReleaseHostLease,
  releaseHostLeaseHolder,
  releaseHostLeasePath,
  releaseReleaseHostLease,
  waitForReleaseHostLease,
} from "./lib/release-host-lease.mjs";

const HELP = `Usage: node scripts/release-host-lease.mjs <command>
The release workflow's lease on its signing host (${releaseHostLeasePath()}).
Storage-admitted builds (run-with-build-storage.mjs) wait while another
release holds it; a self-hosted runner's job-started hook can run \`wait\`.
  hold --ttl-minutes N   Take or refresh the lease for this GitHub Actions run
                         until N minutes from now, and mark this job's later
                         steps as its holder through $GITHUB_ENV
  release                Remove the lease if this run holds it
  wait                   Wait while another release holds the lease
  path                   Print the lease file
`;

export async function runReleaseHostLease(
  args,
  {
    environment = process.env,
    pathname = releaseHostLeasePath(),
    wait = waitForReleaseHostLease,
    print = (line) => process.stdout.write(`${line}\n`),
    nowMs = Date.now,
  } = {},
) {
  const { values, positionals } = parseArgs({
    args,
    allowPositionals: true,
    options: { help: { type: "boolean" }, "ttl-minutes": { type: "string" } },
  });
  const [command, ...extra] = positionals;
  if (values.help) return print(HELP);
  if (extra.length || (values["ttl-minutes"] !== undefined) !== (command === "hold")) {
    throw new Error(`usage: release-host-lease.mjs <hold --ttl-minutes N|release|wait|path>`);
  }
  if (command === "path") return print(pathname);
  if (command === "wait") {
    await wait({ pathname, environment });
    return undefined;
  }
  const holder = releaseHostLeaseHolder(environment);
  if (command === "release") {
    print(releaseReleaseHostLease({ pathname, holder })
      ? `released the release host lease of ${holder}`
      : `${holder} does not hold the release host lease`);
    return undefined;
  }
  if (command !== "hold") throw new Error(`unknown command: ${command ?? "(none)"}`);
  if (!/^\d{1,4}$/u.test(values["ttl-minutes"]) || Number(values["ttl-minutes"]) === 0) {
    throw new Error("--ttl-minutes takes a positive whole number of minutes");
  }
  if (!environment.GITHUB_ENV) throw new Error("hold marks the job's later steps through $GITHUB_ENV");
  const { lease, replaced } = holdReleaseHostLease({
    pathname,
    holder,
    label: environment.GITHUB_JOB ? `${environment.GITHUB_WORKFLOW ?? "release"} / ${environment.GITHUB_JOB}` : "release",
    ttlMs: Number(values["ttl-minutes"]) * 60_000,
    nowMs: nowMs(),
  });
  fs.appendFileSync(environment.GITHUB_ENV, `${RELEASE_HOST_LEASE_ENV}=${holder}\n`);
  // The release concurrency group runs one release at a time, so a lease that
  // another run still holds was left by a run that never reached its release.
  if (replaced) print(`::warning::Took over the release host lease that ${replaced.holder} left behind`);
  print(`${holder} holds the release host until ${new Date(lease.expiresAtUnixMs).toISOString()}: ${pathname}`);
  return undefined;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  runReleaseHostLease(process.argv.slice(2)).catch((error) => {
    process.stderr.write(`${error.message}\n`);
    process.exitCode = 1;
  });
}
