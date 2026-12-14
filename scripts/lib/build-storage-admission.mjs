import { resolve } from "node:path";
import { formatBuildStorageReservationDiagnostics } from "./build-storage-diagnostics.mjs";
import {
  buildStorageHostPolicyPath,
  buildStoragePolicy,
} from "./build-storage-host.mjs";
import {
  adoptBuildStorageReservation,
  BUILD_STORAGE_RESERVATION_ENV,
  buildStorageReservationRoot,
  reserveBuildStorage,
} from "./build-storage-reservation.mjs";
import {
  availableBytes,
  reclaim,
  repositoryRoots,
} from "./disk-reclaim.mjs";
import {
  buildStorageClass,
  buildStorageRequestBytes,
  formatBytes,
  GIB,
  reclaimNeed,
} from "./disk-space.mjs";
import {
  describeWarmBuildOutput,
  observeWarmBuildOutput,
} from "./warm-build-output.mjs";

/** The bytes a build reserves. An explicit `requestedBytes` stands as given:
 * a helper build outside the classes, or a disposable runner's zero. A class
 * build requests what it can still add: its budget minus the warm output
 * already in its own target directories. Only a class-sized reservation
 * records its class, because a descendant adopts it by that class budget. */
function storageRequest({
  buildClass, requestedBytes, checkout, environment, observeWarmOutput,
}) {
  if (requestedBytes !== undefined || buildClass === undefined) {
    return { bytes: requestedBytes ?? 0, sizing: null };
  }
  const { budgetBytes, cargoWorkspaces } = buildStorageClass(buildClass);
  const warm = observeWarmOutput({
    checkout, workspaces: cargoWorkspaces, environment,
  });
  return {
    bytes: buildStorageRequestBytes({ budgetBytes, warmBytes: warm.bytes }),
    sizing: { buildClass, budgetBytes, warm },
  };
}

/** The request as every admission line states it, with the class budget and
 * the warm output it counted, so a refusal names the real shortfall. */
function describeRequest({ bytes, sizing }) {
  if (!sizing) return formatBytes(bytes);
  const { buildClass, budgetBytes, warm } = sizing;
  const budget = `${formatBytes(budgetBytes)} ${buildClass} budget`;
  const warmOutput = describeWarmBuildOutput(warm);
  if (warm.bytes <= 0) return `${formatBytes(bytes)} (${budget}; ${warmOutput})`;
  const minimum = bytes > budgetBytes - warm.bytes ? ", raised to the minimum" : "";
  return `${formatBytes(bytes)} (${budget} − ${warmOutput}${minimum})`;
}

function capacityUnavailableMessage(label, available, request, admission) {
  return [
    `${label} was not started — storage admission could not establish authoritative capacity (${admission.reason}).`,
    `physical ${formatBytes(available)}, request ${describeRequest(request)}.`,
    formatBuildStorageReservationDiagnostics(admission.diagnostics),
    "Inspect without deleting caches: pnpm disk:status",
  ].join("\n");
}

/** Why safe reclaim may not free space for a short build: the refusal states
 * the reason in place of an attempt, with the next step that applies to the
 * free space the build needs. */
const CACHES_PRESERVED = Object.freeze({
  reason:
    "Cache preservation is enabled (DURE_BUILD_PRESERVE_CACHES=1); no automatic reclamation was attempted.",
  inspection: () => "Inspect without deleting caches: pnpm disk:status",
});

/** A host that did not opt in as a shared build host: nothing of another
 * worktree's is removed without the person asking, so the refusal names the
 * dry run and the command that would free what this build needs. */
const RECLAIM_NOT_AUTOMATIC = Object.freeze({
  reason:
    "Build outputs of other worktrees are not removed automatically on this machine.",
  inspection: (requiredBytes) => {
    const goal = `--goal=${Math.ceil(requiredBytes / GIB)}`;
    return [
      `To see which landed, clean, idle build outputs would free it: pnpm disk:gc ${goal}`,
      `To remove them: pnpm disk:gc --apply ${goal}`,
    ].join("\n");
  },
});

/** The volume a build is admitted against, and the checkout it builds in. A
 * git checkout is admitted on its main checkout, whose registered worktrees
 * hold the landed outputs safe reclaim may remove. A tree without a readable
 * checkout (an exported source archive, or a host without git) is admitted on
 * its own volume and has nothing to reclaim; the disk tools, which inspect
 * worktrees, do not apply. */
function admissionVolume(cwd) {
  try {
    const roots = repositoryRoots(cwd);
    return {
      root: roots.mainRoot, checkout: roots.currentWorktree, reclaimBlocker: null,
    };
  } catch {
    const root = resolve(cwd);
    return {
      root,
      checkout: root,
      reclaimBlocker: {
        reason: `No git checkout could be read at ${root}, so no build outputs were reclaimed automatically.`,
        inspection: () => null,
      },
    };
  }
}

function unreclaimedRefusal(
  label, available, required, diagnostics, blocker, requirement = null,
) {
  return {
    ok: false,
    report: null,
    availableBytes: available,
    reservation: null,
    message: [
      `${label} was not started — it needs ${formatBytes(required)} free; this volume has ${formatBytes(available)}.`,
      requirement,
      blocker.reason,
      formatBuildStorageReservationDiagnostics(diagnostics),
      blocker.inspection(required),
      "Retry after capacity or the listed reservations change.",
    ].filter(Boolean).join("\n"),
  };
}

function requirementLine(floorBytes, request, reservedBytes) {
  return `Requirement: ${formatBytes(floorBytes)} floor + ${describeRequest(request)} for this build + ` +
    `${formatBytes(reservedBytes)} reserved by other builds.`;
}

function notStarted(label, error, availableBytes = null, report = null) {
  return {
    ok: false,
    message: `${label} was not started — ${error.message}`,
    report,
    availableBytes,
    reservation: null,
  };
}

/** One admission boundary for build growth: take the floor and reclaim
 * policy of the host it runs on (`build-storage-host.mjs`), size a class
 * build's request by its warm output, adopt an inherited capability or
 * publish a host-wide reservation, run only safe reclaim when capacity is
 * insufficient and the host allows it, then retry once against a fresh
 * physical observation. An explicit `floorBytes` or `goalBytes` replaces the
 * host's. */
export function ensureHeadroom({
  cwd = process.cwd(),
  buildClass,
  floorBytes: explicitFloorBytes,
  goalBytes: explicitGoalBytes,
  label = "build",
  log = console.error,
  requestedBytes: explicitRequestedBytes,
  reservationRoot = buildStorageReservationRoot(),
  environment = process.env,
  hostPolicyPath = buildStorageHostPolicyPath(),
  observeAvailableBytes = availableBytes,
  observeWarmOutput = observeWarmBuildOutput,
  reclaimOutputs = reclaim,
  reservationOptions = {},
  reserve = reserveBuildStorage,
} = {}) {
  let policy;
  try {
    policy = buildStoragePolicy({
      buildClass, environment, policyPath: hostPolicyPath,
    });
  } catch (error) {
    return notStarted(label, error);
  }
  const floorBytes = explicitFloorBytes ?? policy.floorBytes;
  const goalBytes = explicitGoalBytes ?? policy.goalBytes;
  const volume = admissionVolume(cwd);
  const root = volume.root;
  const reclaimBlocker =
    volume.reclaimBlocker ??
    (environment.DURE_BUILD_PRESERVE_CACHES === "1" ? CACHES_PRESERVED : null) ??
    (policy.reclaims ? null : RECLAIM_NOT_AUTOMATIC);
  const request = storageRequest({
    buildClass,
    requestedBytes: policy.reserves ? explicitRequestedBytes : 0,
    checkout: volume.checkout,
    environment,
    observeWarmOutput,
  });
  const requestedBytes = request.bytes;
  const admitted = (available, reservation, report = null) => {
    if (request.sizing) {
      log(
        `${label}: reserved ${describeRequest(request)} for this build; ` +
          `${formatBytes(available)} free.`,
      );
    }
    return { ok: true, message: null, report, availableBytes: available, reservation };
  };

  const before = observeAvailableBytes(root);
  if (requestedBytes > 0) {
    const inherited = environment[BUILD_STORAGE_RESERVATION_ENV];
    if (inherited) {
      let reservation;
      try {
        reservation = adoptBuildStorageReservation({
          ...reservationOptions,
          capability: inherited,
          cwd: root,
          coverBytes: request.sizing?.budgetBytes ?? requestedBytes,
          reservationRoot,
        });
      } catch {
        reservation = null;
      }
      if (reservation) {
        return {
          ok: true,
          message: null,
          report: null,
          availableBytes: before,
          reservation,
        };
      }
    }

    let admission;
    try {
      admission = reserve({
        ...reservationOptions,
        availableBytes: before,
        cwd: root,
        ownerCwd: cwd,
        buildClass: request.sizing?.buildClass,
        floorBytes,
        label,
        requestedBytes,
        reservationRoot,
      });
    } catch (error) {
      return notStarted(label, error, before);
    }
    if (admission.ok) return admitted(before, admission.reservation);
    if (admission.reason !== "insufficient_unreserved_space") {
      return {
        ok: false,
        message: capacityUnavailableMessage(label, before, request, admission),
        report: null,
        availableBytes: before,
        reservation: null,
      };
    }

    const existingReservedBytes = Math.max(0, admission.reservedBytes ?? 0);
    const requiredFloor = floorBytes + existingReservedBytes + requestedBytes;
    const requiredGoal = goalBytes + existingReservedBytes + requestedBytes;
    if (reclaimBlocker) {
      return unreclaimedRefusal(
        label, before, requiredFloor, admission.diagnostics, reclaimBlocker,
        requirementLine(floorBytes, request, existingReservedBytes),
      );
    }
    // State the requirement the reservation actually enforces. Reporting only
    // the floor next to physical free space reads as a contradiction whenever
    // physical free exceeds the floor, which is the common case: the request
    // and peer reservations are what push unreserved capacity under it.
    log(
      `${label}: needs ${formatBytes(requiredFloor)} free — ` +
        `${formatBytes(floorBytes)} floor + ${describeRequest(request)} for this build + ` +
        `${formatBytes(existingReservedBytes)} reserved by other builds — ` +
        `but the volume has ${formatBytes(before)}. ` +
        "Reclaiming landed, clean, idle build outputs — pnpm disk:gc",
    );
    const report = reclaimOutputs({
      cwd,
      apply: true,
      floorBytes: requiredFloor,
      goalBytes: requiredGoal,
    });
    const after = report.availableAfter ?? observeAvailableBytes(root);
    let retried;
    try {
      retried = reserve({
        ...reservationOptions,
        availableBytes: after,
        cwd: root,
        ownerCwd: cwd,
        buildClass: request.sizing?.buildClass,
        floorBytes,
        label,
        requestedBytes,
        reservationRoot,
      });
    } catch (error) {
      return notStarted(label, error, after, report);
    }
    if (retried.ok) {
      log(
        `${label}: admitted after reclaiming ${report.removed.length} build outputs ` +
          `(${formatBytes(after)} physical free)`,
      );
      return admitted(after, retried.reservation, report);
    }
    if (retried.reason !== "insufficient_unreserved_space") {
      return {
        ok: false,
        availableBytes: after,
        report,
        reservation: null,
        message: capacityUnavailableMessage(label, after, request, retried),
      };
    }
    const retriedReservedBytes = Math.max(0, retried.reservedBytes ?? 0);
    return {
      ok: false,
      availableBytes: after,
      report,
      reservation: null,
      message: [
        `${label} was not started — it needs ${formatBytes(
          floorBytes + retriedReservedBytes + requestedBytes,
        )} of free space and this volume has ${formatBytes(after)}.`,
        requirementLine(floorBytes, request, retriedReservedBytes),
        `Safe reclaim removed ${report.removed.length} outputs (${formatBytes(report.removedBytes)}).`,
        formatBuildStorageReservationDiagnostics(retried.diagnostics),
        "Starting anyway could exhaust the shared volume. Inspect without deleting caches: pnpm disk:status",
        "Retry after capacity or the listed reservations change; repeated retries do not release live reservations.",
      ].join("\n"),
    };
  }

  const need = reclaimNeed({ availBytes: before, floorBytes, goalBytes });
  if (need.unknown || !need.belowFloor) {
    return {
      ok: true,
      message: null,
      report: null,
      availableBytes: before,
      reservation: null,
    };
  }

  if (reclaimBlocker) {
    return unreclaimedRefusal(label, before, floorBytes, undefined, reclaimBlocker);
  }

  log(
    `${label}: ${formatBytes(before)} free is below the ${formatBytes(floorBytes)} floor. ` +
      "Reclaiming landed, clean, idle build outputs — pnpm disk:gc",
  );
  const report = reclaimOutputs({ cwd, apply: true, floorBytes, goalBytes });
  const after = report.availableAfter ?? observeAvailableBytes(root);
  if (typeof after === "number" && after >= floorBytes) {
    log(
      `${label}: admitted after reclaiming ${report.removed.length} build outputs ` +
        `(${formatBytes(after)} free)`,
    );
    return {
      ok: true,
      message: null,
      report,
      availableBytes: after,
      reservation: null,
    };
  }
  return {
    ok: false,
    availableBytes: after,
    report,
    reservation: null,
    message: [
      `${label} was not started — it needs ${formatBytes(floorBytes)} free; this volume has ${formatBytes(after)}.`,
      `Safe reclaim removed ${report.removed.length} outputs (${formatBytes(report.removedBytes)}), which is not enough.`,
      "Building now would fail with `No space left on device` and stop other builds on this volume.",
      "Inspect without deleting caches: pnpm disk:status",
      "To include idle worktrees that are not landed or have changes: pnpm disk:gc --aggressive --apply",
      "Do not remove worktrees to make room; check what else uses the volume first.",
    ].join("\n"),
  };
}

export function assertHeadroom(options, observe = ensureHeadroom) {
  const headroom = observe(options);
  if (!headroom.ok) throw new Error(headroom.message);
  return headroom;
}
