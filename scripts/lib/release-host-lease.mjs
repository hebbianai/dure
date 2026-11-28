import { readFileSync, unlinkSync } from "node:fs";
import { userInfo } from "node:os";
import { dirname, join } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { appRootUnder } from "./dure-home.mjs";
import { writeAtomicFile } from "./durable-file.mjs";
import { assertOwnerOnlyDirectory, ownerOnlyFileStat } from "./owner-only-state.mjs";

/** One release at a time holds the signing host, from its pre-tag admission
 * until its last signing job, so heavy work that honours the lease (storage
 * admitted builds, other runners' job-started hooks) waits instead of
 * competing with it (#836).
 *
 * The holder is the workflow run, not a process: the release's jobs run in
 * separate runner workers. Each job on the host refreshes the expiry to cover
 * itself and the gap to the next one, a final job releases it, and an expired
 * lease is free, so a crashed run cannot hold the host forever. */

const SCHEMA_VERSION = 1;
/** Carried by every process of the holding release (through $GITHUB_ENV), so
 * the release's own builds never wait for its lease. */
export const RELEASE_HOST_LEASE_ENV = "DURE_RELEASE_HOST_LEASE_V1";
const POLL_MS = 30_000;
const DESCRIPTION = "release host lease";
const MAX_RECORD_BYTES = 4_096;
const WAIT_REPORT_INTERVAL_MS = 10 * 60_000;

/** Fixed per account, like build storage reservations: a disposable HOME or
 * DURE_HOME must not hide the lease from work on the same host. */
export function releaseHostLeasePath(accountHome = userInfo().homedir) {
  return join(appRootUnder(accountHome), "release-host-lease-v1", "lease.json");
}

/** A rerun of failed jobs keeps its run id, so it keeps the same holder. */
export function releaseHostLeaseHolder(environment = process.env) {
  const repository = environment.GITHUB_REPOSITORY ?? "";
  const runId = environment.GITHUB_RUN_ID ?? "";
  if (!/^[\w.-]+\/[\w.-]+$/u.test(repository) || !/^\d+$/u.test(runId)) {
    throw new Error("release_host_lease_holder_unavailable: GITHUB_REPOSITORY and GITHUB_RUN_ID identify the holding workflow run");
  }
  return `${repository}#${runId}`;
}

function positiveInteger(value, field) {
  if (!Number.isSafeInteger(value) || value <= 0) throw new Error(`invalid release host lease ${field}`);
  return value;
}

function boundedString(value, field) {
  if (typeof value !== "string" || value.length === 0 || value.length > 256) {
    throw new Error(`invalid release host lease ${field}`);
  }
  return value;
}

function parseReleaseHostLease(source) {
  const value = JSON.parse(source);
  if (value?.schemaVersion !== SCHEMA_VERSION) {
    throw new Error("unsupported release host lease schema");
  }
  return Object.freeze({
    schemaVersion: SCHEMA_VERSION,
    holder: boundedString(value.holder, "holder"),
    label: boundedString(value.label, "label"),
    acquiredAtUnixMs: positiveInteger(value.acquiredAtUnixMs, "acquisition time"),
    expiresAtUnixMs: positiveInteger(value.expiresAtUnixMs, "expiry time"),
  });
}

/** free, held, expired or invalid; only held keeps other work waiting. */
export function observeReleaseHostLease({ pathname = releaseHostLeasePath(), nowMs = Date.now() } = {}) {
  let lease;
  try {
    ownerOnlyFileStat(pathname, { description: DESCRIPTION, maxBytes: MAX_RECORD_BYTES });
    lease = parseReleaseHostLease(readFileSync(pathname, "utf8"));
  } catch (error) {
    if (error?.code === "ENOENT") return { state: "free", pathname };
    return { state: "invalid", pathname, reason: error.message };
  }
  return { state: nowMs < lease.expiresAtUnixMs ? "held" : "expired", pathname, lease };
}

/** Take or refresh the lease for holder; the workflow's concurrency group
 * already admits one release at a time, so another holder's lease is stale. */
export function holdReleaseHostLease({
  pathname = releaseHostLeasePath(),
  holder,
  label,
  ttlMs,
  nowMs = Date.now(),
}) {
  boundedString(holder, "holder");
  boundedString(label, "label");
  positiveInteger(ttlMs, "TTL");
  assertOwnerOnlyDirectory(dirname(pathname), { description: DESCRIPTION });
  const previous = observeReleaseHostLease({ pathname, nowMs });
  const refreshed = previous.lease?.holder === holder;
  const lease = Object.freeze({
    schemaVersion: SCHEMA_VERSION,
    holder,
    label,
    acquiredAtUnixMs: refreshed ? previous.lease.acquiredAtUnixMs : nowMs,
    expiresAtUnixMs: nowMs + ttlMs,
  });
  writeAtomicFile(pathname, `${JSON.stringify(lease)}\n`);
  return { lease, replaced: !refreshed && previous.state === "held" ? previous.lease : null };
}

/** Remove the lease only when holder holds it. */
export function releaseReleaseHostLease({ pathname = releaseHostLeasePath(), holder }) {
  const observed = observeReleaseHostLease({ pathname, nowMs: 0 });
  if (observed.lease?.holder !== holder) return false;
  try {
    unlinkSync(pathname);
    return true;
  } catch (error) {
    if (error?.code === "ENOENT") return false;
    throw error;
  }
}

/** Wait while another release holds the host. The holding release's own
 * processes, an expired lease and an unreadable one never wait. */
export async function waitForReleaseHostLease({
  pathname = releaseHostLeasePath(),
  environment = process.env,
  now = Date.now,
  sleep = (ms) => delay(ms),
  log = (line) => process.stderr.write(`[release-host-lease] ${line}\n`),
  pollMs = POLL_MS,
} = {}) {
  let reportedAt = null;
  for (;;) {
    const observed = observeReleaseHostLease({ pathname, nowMs: now() });
    if (observed.state === "invalid") {
      log(`not waiting for an unreadable lease (${observed.reason}): ${pathname}`);
      return observed;
    }
    if (observed.state !== "held" || observed.lease.holder === environment[RELEASE_HOST_LEASE_ENV]) {
      if (reportedAt !== null) log(`the release host lease is ${observed.state}; continuing`);
      return observed;
    }
    const { holder, label, expiresAtUnixMs } = observed.lease;
    if (reportedAt === null || now() - reportedAt >= WAIT_REPORT_INTERVAL_MS) {
      log(`waiting while ${holder} (${label}) holds this host, at most until ${new Date(expiresAtUnixMs).toISOString()}: ${pathname}`);
      reportedAt = now();
    }
    await sleep(Math.max(1, Math.min(pollMs, expiresAtUnixMs - now())));
  }
}
