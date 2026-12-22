import {
  linkSync,
  readFileSync,
  unlinkSync,
} from "node:fs";
import { createConnection } from "node:net";
import { dirname } from "node:path";
import {
  CHILD_IDENTITY_TIMEOUT_MS,
  parseDevLaunchGeneration,
} from "./dev-launch-contract.mjs";
import {
  delay,
  descriptorPath,
  isOwner,
  readDescriptor,
  safeLstat,
} from "./dev-launch-client.mjs";
import { fsyncDirectory } from "./durable-file.mjs";
import {
  observeProcessIdentity as readProcessIdentity,
  observeProcessLiveness,
} from "./process-identity.mjs";
import {
  launchRuntimeState,
  retireOwnedLaunch,
} from "./dev-launch-retirement.mjs";

export async function observeProcessIdentity(pid) {
  const deadline = Date.now() + CHILD_IDENTITY_TIMEOUT_MS;
  do {
    const identity = await readProcessIdentity(pid, {
      timeoutMs: Math.max(1, deadline - Date.now()),
    });
    if (identity) return identity;
    await delay(20);
  } while (Date.now() < deadline);
  return null;
}

export function waitForServerClose(server) {
  return new Promise((resolve) => server.close(resolve));
}

export function listen(server, socketPath) {
  return new Promise((resolve, reject) => {
    const onError = (error) => {
      server.off("listening", onListening);
      reject(error);
    };
    const onListening = () => {
      server.off("error", onError);
      resolve();
    };
    server.once("error", onError);
    server.once("listening", onListening);
    server.listen(socketPath);
  });
}

export function probeSocket(socketPath, timeoutMs = 250) {
  return new Promise((resolve) => {
    const connection = createConnection(socketPath);
    let settled = false;
    const finish = (connected) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      connection.destroy();
      resolve(connected);
    };
    const timer = setTimeout(() => finish(false), timeoutMs);
    connection.once("connect", () => finish(true));
    connection.once("error", () => finish(false));
  });
}

export function unlinkExactSocket(pathname) {
  if (process.platform === "win32") return;
  const stat = safeLstat(pathname);
  if (!stat) return;
  if (
    stat.isSymbolicLink() ||
    !stat.isSocket() ||
    !isOwner(stat)
  ) {
    throw new Error(`refusing to remove unsafe supervisor socket: ${pathname}`);
  }
  unlinkSync(pathname);
}

export function sameFile(left, right) {
  return left.dev === right.dev && left.ino === right.ino;
}

export function descriptorClaimPath(pathname, supervisorGeneration) {
  const generation = parseDevLaunchGeneration(
    supervisorGeneration,
    "recovery claim generation",
  );
  return `${pathname}.claim-${generation}`;
}

export function releaseDescriptorClaim(claim) {
  if (!claim) return;
  const stat = safeLstat(claim.pathname);
  if (
    !stat ||
    stat.isSymbolicLink() ||
    !stat.isFile() ||
    !isOwner(stat) ||
    !sameFile(stat, claim.stat) ||
    readFileSync(claim.pathname, "utf8") !== claim.source
  ) {
    throw new Error(
      `dev launch supervisor recovery claim changed: ${claim.pathname}`,
    );
  }
  unlinkSync(claim.pathname);
  fsyncDirectory(dirname(claim.pathname));
}

export function claimStaleDescriptor(
  snapshot,
  { linkDescriptor = linkSync } = {},
) {
  const claimPathname = descriptorClaimPath(
    snapshot.pathname,
    snapshot.value?.supervisor?.generation,
  );
  try {
    linkDescriptor(snapshot.pathname, claimPathname);
  } catch (error) {
    if (error?.code === "EEXIST") {
      throw new Error(
        "dev launch supervisor recovery stopped before claimant publication",
      );
    }
    if (error?.code === "ENOENT") {
      throw new Error(
        "dev launch supervisor authority changed during stale recovery",
      );
    }
    throw error;
  }
  const claim = {
    pathname: claimPathname,
    source: null,
    stat: null,
  };
  try {
    claim.stat = safeLstat(claimPathname);
    claim.source = claim.stat
      ? readFileSync(claimPathname, "utf8")
      : null;
    const current = safeLstat(snapshot.pathname);
    if (
      !claim.stat ||
      claim.stat.isSymbolicLink() ||
      !claim.stat.isFile() ||
      !isOwner(claim.stat) ||
      !current ||
      !sameFile(claim.stat, snapshot.stat) ||
      !sameFile(current, snapshot.stat) ||
      claim.source !== snapshot.source ||
      readFileSync(snapshot.pathname, "utf8") !== snapshot.source ||
      readFileSync(claim.pathname, "utf8") !== claim.source
    ) {
      throw new Error(
        "dev launch supervisor descriptor changed during stale recovery",
      );
    }
    fsyncDirectory(dirname(claim.pathname));
    return claim;
  } catch (error) {
    try {
      releaseDescriptorClaim(claim);
    } catch (cleanupError) {
      throw new Error(`${error.message}; recovery claim cleanup failed: ${cleanupError.message}`);
    }
    throw error;
  }
}

export function hasOwnedCleanupObligation(liveness) {
  switch (liveness) {
    case "active":
    case "owned_group":
      return true;
    case "stale":
      return false;
    default:
      throw new Error(`unknown dev launch cleanup liveness: ${liveness}`);
  }
}

export function adoptLaunchRecord(launch) {
  return {
    child: { pid: launch.pid },
    detached: process.platform !== "win32",
    exited: false,
    exit: null,
    exitPromise: new Promise(() => {}),
    launch,
    restarting: false,
    adopted: true,
  };
}

export async function observeAdoptedRuntime(record, label) {
  try {
    return await launchRuntimeState(record.launch, `adopted ${label}`);
  } catch (error) {
    if (error?.code !== "DEV_LAUNCH_OBSERVATION_UNAVAILABLE") throw error;
    return "unknown";
  }
}

export async function frontendReady(frontendAuthority, identity) {
  if (
    !frontendAuthority ||
    await launchRuntimeState(identity, "frontend") !== "active"
  ) {
    return false;
  }
  let ready = false;
  try {
    ready = (await frontendAuthority.probe(identity)) === true;
  } catch {
    return false;
  }
  return (
    ready &&
    await launchRuntimeState(identity, "frontend after readiness probe") ===
      "active"
  );
}

export async function frontendReusable(frontendAuthority, identity) {
  if (!await frontendReady(frontendAuthority, identity)) return false;
  if (
    frontendAuthority.canReuse &&
    !await frontendAuthority.canReuse(identity)
  ) return false;
  return (
    await launchRuntimeState(identity, "frontend after reuse admission") === "active"
  );
}

export async function reclaimStaleDescriptor({
  home,
  channel,
  worktreeRoot,
  frontendAuthority,
  publishClaimant,
  adoptLive = true,
}) {
  const pathname = descriptorPath(home, channel);
  if (!safeLstat(pathname)) return null;
  const snapshot = readDescriptor({ home, channel, worktreeRoot });
  const { value } = snapshot;
  if (await probeSocket(value.socketPath)) {
    throw new Error(
      `dev launch supervisor is already active for ${channel} (pid ${value.supervisor.pid})`,
    );
  }
  if (
    await observeProcessLiveness(value.supervisor) !== "stale"
  ) {
    throw new Error(
      "dev launch supervisor process is still live but its endpoint is unavailable",
    );
  }
  const claim = claimStaleDescriptor(snapshot);
  try {
    const committedLaunch =
      value.state === "handoff" ? value.handoff.previousLaunch : value.launch;
    let launchLiveness = await launchRuntimeState(committedLaunch, "launch");
    const candidateLiveness = await launchRuntimeState(
      value.candidateLaunch,
      "candidate launch",
    );
    if (
      value.state === "handoff" &&
      hasOwnedCleanupObligation(launchLiveness) &&
      hasOwnedCleanupObligation(candidateLiveness)
    ) {
      throw new Error(
        "stale parent handoff retains two live app cleanup obligations",
      );
    }
    const candidateFrontendLiveness = await launchRuntimeState(
      value.candidateFrontend,
      "candidate frontend",
    );
    let frontendLiveness = await launchRuntimeState(
      value.frontend,
      "frontend",
    );
    if (
      hasOwnedCleanupObligation(frontendLiveness) &&
      !frontendAuthority
    ) {
      throw new Error(
        "stale dev launch supervisor retains a live frontend without a compatible readiness authority",
      );
    }
    const frontendIsReady =
      frontendLiveness === "active" &&
      await frontendReady(frontendAuthority, value.frontend);
    frontendLiveness = await launchRuntimeState(value.frontend, "frontend");
    const retireLegacyLaunch =
      launchLiveness === "active" &&
      !committedLaunch?.processGroup;
    const retireLegacyFrontend =
      frontendLiveness === "active" &&
      !value.frontend?.processGroup;
    if (retireLegacyLaunch && candidateLiveness !== "stale") {
      throw new Error(
        "stale legacy launch recovery cannot encode two live cleanup candidates",
      );
    }
    if (
      !adoptLive &&
      (hasOwnedCleanupObligation(launchLiveness) ||
        hasOwnedCleanupObligation(frontendLiveness))
    ) {
      throw new Error(
        "dev launch authority changed while reclaiming a live stale generation",
      );
    }
    publishClaimant(
      {
        launch:
          value.state === "handoff" || retireLegacyLaunch
            ? null
            : value.launch,
        candidateLaunch:
          value.state === "handoff"
            ? hasOwnedCleanupObligation(candidateLiveness)
              ? value.candidateLaunch
              : committedLaunch
            : retireLegacyLaunch
              ? committedLaunch
              : value.candidateLaunch,
        frontend: value.frontend ?? null,
        candidateFrontend: value.candidateFrontend,
        socketPath: value.socketPath,
      },
      { claim, snapshot },
    );
    unlinkExactSocket(value.socketPath);
    if (hasOwnedCleanupObligation(candidateLiveness)) {
      await retireOwnedLaunch(adoptLaunchRecord(value.candidateLaunch));
    }
    if (hasOwnedCleanupObligation(candidateFrontendLiveness)) {
      await retireOwnedLaunch(adoptLaunchRecord(value.candidateFrontend));
    }
    if (
      value.state === "handoff" &&
      hasOwnedCleanupObligation(launchLiveness)
    ) {
      await retireOwnedLaunch(adoptLaunchRecord(committedLaunch));
      launchLiveness = "stale";
    }
    if (value.state !== "handoff" && launchLiveness === "owned_group") {
      await retireOwnedLaunch(adoptLaunchRecord(committedLaunch));
      launchLiveness = "stale";
    }
    if (
      hasOwnedCleanupObligation(frontendLiveness) &&
      (!frontendIsReady || retireLegacyFrontend)
    ) {
      await retireOwnedLaunch(adoptLaunchRecord(value.frontend));
      frontendLiveness = "stale";
    }
    if (retireLegacyLaunch) {
      await retireOwnedLaunch(adoptLaunchRecord(committedLaunch));
      launchLiveness = "stale";
    }
    return {
      claim,
      launch:
        value.state !== "handoff" && launchLiveness === "active"
          ? value.launch
          : null,
      frontend: frontendLiveness === "active" ? value.frontend : null,
    };
  } catch (error) {
    try {
      releaseDescriptorClaim(claim);
    } catch (cleanupError) {
      throw new Error(`${error.message}; recovery claim cleanup failed: ${cleanupError.message}`);
    }
    throw error;
  }
}

