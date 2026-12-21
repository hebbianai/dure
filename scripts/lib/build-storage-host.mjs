import { readFileSync } from "node:fs";
import { userInfo } from "node:os";
import { join } from "node:path";
import { BUILD_HOSTS, buildHostFloorBytes, GIB } from "./disk-space.mjs";
import { appRootUnder } from "./dure-home.mjs";

/** `1` makes this process tree a shared build host, `0` a personal one; it
 *  wins over the host's policy file. */
const SHARED_BUILD_HOST_ENV = "DURE_SHARED_BUILD_HOST";

/** A whole number of GiB that replaces the host's floor for every build. */
const BUILD_FLOOR_ENV = "DURE_BUILD_FLOOR_GIB";

/** `1` keeps a shared host from reclaiming other outputs for this build. */
const PRESERVE_CACHES_ENV = "DURE_BUILD_PRESERVE_CACHES";

/** Every variable that decides a build's storage policy. A launcher that
 *  starts a build with an allowlisted environment passes these on, so the
 *  build is admitted under the same policy as its parent. */
export const BUILD_STORAGE_POLICY_ENV_KEYS = Object.freeze([
  "RUNNER_ENVIRONMENT",
  SHARED_BUILD_HOST_ENV,
  BUILD_FLOOR_ENV,
  PRESERVE_CACHES_ENV,
]);

const HOST_POLICY_FILE = "build-storage-host.json";

/** The host-wide policy file, `{"host": "shared"}` or `{"host": "personal"}`.
 *  It sits beside the build storage reservations under the account's real
 *  home, not `$HOME` or `DURE_HOME`, so a build under a disposable home still
 *  follows the host it runs on. */
export function buildStorageHostPolicyPath(accountHome = userInfo().homedir) {
  return join(appRootUnder(accountHome), HOST_POLICY_FILE);
}

function hostFromPolicyFile(pathname) {
  let source;
  try {
    source = readFileSync(pathname, "utf8");
  } catch (error) {
    if (error?.code === "ENOENT") return null;
    throw new Error(`could not read the build host policy ${pathname}: ${error.message}`);
  }
  let host;
  try {
    host = JSON.parse(source)?.host;
  } catch {
    host = undefined;
  }
  if (host === "shared" || host === "personal") return host;
  throw new Error(
    `the build host policy ${pathname} must hold {"host": "shared"} or {"host": "personal"}`,
  );
}

/** Which kind of host in `BUILD_HOSTS` a build runs on. A GitHub-hosted runner
 *  is disposable whatever else is set; otherwise `DURE_SHARED_BUILD_HOST`, then
 *  the policy file, and a machine that opts into neither is personal. An
 *  unreadable or invalid setting throws instead of guessing: guessing
 *  personal on a shared host would lower its floor under concurrent builds. */
function buildStorageHostKind({
  environment = process.env,
  policyPath = buildStorageHostPolicyPath(),
} = {}) {
  if (environment.RUNNER_ENVIRONMENT === "github-hosted") return "disposable";
  const flag = environment[SHARED_BUILD_HOST_ENV];
  if (flag === "1") return "shared";
  if (flag === "0") return "personal";
  if (flag) throw new Error(`${SHARED_BUILD_HOST_ENV} must be 1 or 0`);
  return hostFromPolicyFile(policyPath) ?? "personal";
}

/** How many native builds this host runs at once: two on a disposable
 *  runner, else one. A setting that cannot be read counts as one, the
 *  cautious choice; the build's storage admission still refuses it. */
export function nativeBuildSlots({
  environment = process.env,
  policyPath = buildStorageHostPolicyPath(),
} = {}) {
  try {
    return BUILD_HOSTS[buildStorageHostKind({ environment, policyPath })].nativeBuilds;
  } catch {
    return 1;
  }
}

function floorOverrideBytes(environment) {
  const value = environment[BUILD_FLOOR_ENV];
  if (!value) return undefined;
  if (!/^\d{1,5}$/u.test(value)) {
    throw new Error(`${BUILD_FLOOR_ENV} must be a whole number of GiB`);
  }
  return Number(value) * GIB;
}

/** The free-space policy one build is admitted under: its host's floor for
 *  its class (or `DURE_BUILD_FLOOR_GIB`), the free space a reclaim aims for,
 *  whether admission may reclaim other worktrees' outputs or reserve space at
 *  all, and whether this build asked to preserve caches. */
export function buildStoragePolicy({
  buildClass,
  environment = process.env,
  policyPath = buildStorageHostPolicyPath(),
} = {}) {
  const kind = buildStorageHostKind({ environment, policyPath });
  const host = BUILD_HOSTS[kind];
  const floorBytes = floorOverrideBytes(environment) ??
    buildHostFloorBytes(host, buildClass);
  return Object.freeze({
    kind,
    floorBytes,
    goalBytes: Math.max(host.goalBytes, floorBytes),
    reclaims: host.reclaims,
    reserves: host.reserves,
    preservesCaches: environment[PRESERVE_CACHES_ENV] === "1",
  });
}
