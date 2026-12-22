import { chmodSync, unlinkSync } from "node:fs";
import { homedir } from "node:os";
import { appControlDirectory } from "./app-channel.mjs";
import {
  DEFAULT_RESTART_SETTLEMENT_TIMEOUT_MS,
  DEV_LAUNCH_FRONTEND_AUTHORITY_CAPABILITY,
  PARENT_RELOAD_CAPABILITY,
  exactParentHandoff,
  parseDevLaunchGeneration,
  parseDevLaunchHmuxProviderIdentity,
  randomIdentity,
  sameDevLaunchIdentity,
  sameOptionalDevLaunchIdentity,
} from "./dev-launch-contract.mjs";
import {
  assertOwnerOnlyDirectory,
  descriptorPath,
  readDescriptor,
  safeLstat,
  socketPathFor,
} from "./dev-launch-client.mjs";
import { requireDevLaunchAdmission } from "./dev-launch-admission.mjs";
import { normalizeFrontendAuthority } from "./dev-frontend-authority.mjs";
import { fsyncDirectory } from "./durable-file.mjs";
import { observeProcessIdentity as readProcessIdentity } from "./process-identity.mjs";
import {
  candidateCleanupAuthority,
  launchRetired,
  launchRuntimeState,
  retireOwnedLaunch,
  settleOwnedLaunchRetirement,
} from "./dev-launch-retirement.mjs";
import {
  adoptLaunchRecord,
  claimStaleDescriptor,
  hasOwnedCleanupObligation,
  listen,
  probeSocket,
  reclaimStaleDescriptor,
  releaseDescriptorClaim,
  unlinkExactSocket,
} from "./dev-launch-descriptor-reclaim.mjs";
import {
  preflightDevLaunchParentResume,
  spawnAppCandidate,
} from "./dev-launch-candidate-runtime.mjs";
import { createSupervisorSession } from "./dev-launch-session-authority.mjs";
import { createFrontendMonitor } from "./dev-launch-frontend-monitor.mjs";
import { createControlServer } from "./dev-launch-control-server.mjs";

export {
  claimStaleDescriptor,
  preflightDevLaunchParentResume,
  reclaimStaleDescriptor,
};

export async function superviseDevLaunch({
  home = homedir(),
  worktreeRoot,
  channel,
  command,
  args = [],
  spawnOptions = {},
  frontend,
  prepareInitialLaunch,
  prepareLaunch,
  sourceGeneration,
  hmuxProviderIdentity,
  parentHandoff,
  preflightParent,
  reloadParent,
  restartSettlementTimeoutMs = DEFAULT_RESTART_SETTLEMENT_TIMEOUT_MS,
}) {
  await requireDevLaunchAdmission();
  const controlDirectory = appControlDirectory(home, channel);
  assertOwnerOnlyDirectory(controlDirectory, { create: true });
  const descriptorPathname = descriptorPath(home, channel);
  const frontendAuthority = normalizeFrontendAuthority(frontend);
  if (sourceGeneration !== undefined) {
    parseDevLaunchGeneration(sourceGeneration, "source generation");
  }
  const startupHmuxIdentity =
    parseDevLaunchHmuxProviderIdentity(hmuxProviderIdentity);
  if (
    !Number.isSafeInteger(restartSettlementTimeoutMs) ||
    restartSettlementTimeoutMs < 1
  ) {
    throw new Error(
      "dev launch restart settlement timeout must be a positive integer",
    );
  }
  const inheritedHandoff =
    parentHandoff === undefined
      ? undefined
      : exactParentHandoff(parentHandoff, { channel, worktreeRoot });
  if (
    !frontendAuthority &&
    inheritedHandoff?.previousFrontend &&
    hasOwnedCleanupObligation(
      await launchRuntimeState(
        inheritedHandoff.previousFrontend,
        "inherited frontend",
      ),
    )
  ) {
    throw new Error(
      "dev launch parent handoff retains a live frontend without a compatible readiness authority",
    );
  }
  const capability = randomIdentity();
  const supervisorIdentity = await readProcessIdentity(process.pid);
  if (!supervisorIdentity) {
    throw new Error("could not bind dev launcher supervisor process identity");
  }
  const supervisor = {
    pid: process.pid,
    processIdentity: supervisorIdentity,
    generation:
      inheritedHandoff?.targetSupervisorGeneration ?? randomIdentity(),
  };
  let inheritedDescriptorSnapshot;
  if (inheritedHandoff) {
    inheritedDescriptorSnapshot = readDescriptor({
      home,
      channel,
      worktreeRoot,
    });
    const predecessor = inheritedDescriptorSnapshot.value;
    if (
      predecessor.state !== "handoff" ||
      predecessor.handoff.phase !== "exec_pending" ||
      predecessor.handoff.requestId !== inheritedHandoff.requestId ||
      predecessor.handoff.capability !== inheritedHandoff.capability ||
      predecessor.handoff.targetSupervisorGeneration !==
        supervisor.generation ||
      predecessor.handoff.targetSourceGeneration !== sourceGeneration ||
      !sameDevLaunchIdentity(
        predecessor.handoff.previousSupervisor,
        inheritedHandoff.previousSupervisor,
      ) ||
      !sameDevLaunchIdentity(
        predecessor.handoff.previousLaunch,
        inheritedHandoff.previousLaunch,
      ) ||
      !sameOptionalDevLaunchIdentity(
        predecessor.handoff.previousFrontend,
        inheritedHandoff.previousFrontend,
      ) ||
      !sameOptionalDevLaunchIdentity(
        predecessor.frontend,
        inheritedHandoff.previousFrontend,
      ) ||
      predecessor.supervisor.pid !== process.pid ||
      predecessor.supervisor.processIdentity !== supervisorIdentity
    ) {
      throw new Error(
        "dev launch parent handoff does not match the committed predecessor",
      );
    }
    if (await probeSocket(predecessor.socketPath)) {
      throw new Error("dev launch predecessor endpoint is still active");
    }
    unlinkExactSocket(predecessor.socketPath);
  }
  const socketPath = socketPathFor(
    worktreeRoot,
    channel,
    supervisor.generation,
  );
  if (safeLstat(socketPath)) {
    throw new Error(`dev launch supervisor socket already exists: ${socketPath}`);
  }
  const baseCapabilities = [
    "child_restart",
    ...(frontendAuthority
      ? [DEV_LAUNCH_FRONTEND_AUTHORITY_CAPABILITY]
      : []),
    ...(sourceGeneration &&
    typeof preflightParent === "function" &&
    typeof reloadParent === "function"
      ? [PARENT_RELOAD_CAPABILITY]
      : []),
  ];
  const session = createSupervisorSession({
    home,
    worktreeRoot,
    channel,
    command,
    args,
    spawnOptions,
    prepareInitialLaunch,
    prepareLaunch,
    frontendAuthority,
    sourceGeneration,
    startupHmuxIdentity,
    inheritedHandoff,
    preflightParent,
    reloadParent,
    restartSettlementTimeoutMs,
    controlDirectory,
    descriptorPathname,
    capability,
    supervisor,
    socketPath,
    baseCapabilities,
  });
  const {
    inheritedActivation,
    descriptorValue,
    startupAuthority,
    requireLifecycleAuthority,
    commitDescriptor,
    publishRecoveryClaimant,
    preparingDescriptor,
    observeLifecycle,
    enterStopping,
    restartTransactions,
    retainRecordForRecovery,
    publishInheritedFailure,
    publishHmuxStartupFailure,
    stopController,
    bindOwnedAppCandidate,
    activateOwnedAppCandidate,
    publishAppCandidate,
    publishPreparingProjection,
    finishFromLaunchExit,
  } = session;
  const recovered = inheritedHandoff
    ? null
    : await reclaimStaleDescriptor({
        home,
        channel,
        worktreeRoot,
        frontendAuthority,
        publishClaimant: publishRecoveryClaimant,
      });
  session.current = recovered?.launch
    ? adoptLaunchRecord(recovered.launch)
    : null;
  session.frontendRecord = inheritedHandoff?.previousFrontend
    ? adoptLaunchRecord(inheritedHandoff.previousFrontend)
    : recovered?.frontend
      ? adoptLaunchRecord(recovered.frontend)
      : null;
  if (inheritedHandoff) {
    commitDescriptor(preparingDescriptor(), {
      authority: startupAuthority,
      expectedSnapshot: inheritedDescriptorSnapshot,
    });
  } else if (recovered) {
    try {
      commitDescriptor(preparingDescriptor(), { authority: startupAuthority });
    } finally {
      releaseDescriptorClaim(recovered.claim);
    }
  } else {
    try {
      commitDescriptor(preparingDescriptor(), {
        authority: startupAuthority,
        create: true,
      });
    } catch (error) {
      if (error?.code !== "EEXIST") throw error;
      const contended = await reclaimStaleDescriptor({
        home,
        channel,
        worktreeRoot,
        frontendAuthority,
        publishClaimant: publishRecoveryClaimant,
        adoptLive: false,
      });
      if (!contended) {
        throw new Error(
          "dev launch supervisor authority changed after descriptor contention",
        );
      }
      try {
        commitDescriptor(preparingDescriptor(), {
          authority: startupAuthority,
        });
      } finally {
        releaseDescriptorClaim(contended.claim);
      }
    }
  }
  const frontendMonitor = createFrontendMonitor(session);
  const {
    monitorAdoptedFrontendExit,
    monitorAdoptedLaunch,
    requireAdmittedFrontendReady,
    requireLaunchActive,
    ensureFrontendReady,
    prepareNextLaunch,
  } = frontendMonitor;
  const { server, closeControlEndpoint } = createControlServer(
    session,
    frontendMonitor,
  );
  const cleanup = async ({ preserveDescriptor = false } = {}) => {
    for (const transaction of restartTransactions.values()) {
      transaction.finishObservation?.();
    }
    await closeControlEndpoint();
    if (!preserveDescriptor) {
      const latest = safeLstat(descriptorPathname)
        ? readDescriptor({ home, channel, worktreeRoot }).value
        : null;
      if (latest && sameDevLaunchIdentity(latest.supervisor, supervisor)) {
        unlinkSync(descriptorPathname);
        fsyncDirectory(controlDirectory);
      }
    }
    unlinkExactSocket(socketPath);
  };

  const stopFromSignal = (signal) => {
    if (session.stopping) return;
    const authority = enterStopping();
    let failure;
    if (inheritedHandoff && session.handoffCommitted) {
      failure = new Error(
        `dev launch parent successor received ${signal} before activation`,
      );
      try {
        publishInheritedFailure(failure, authority);
      } catch (error) {
        failure = new Error(
          `${failure.message}; failure receipt could not be persisted: ${error.message}`,
        );
      }
    }
    stopController.abort(signal);
    session.finish(
      failure
        ? { code: 1, signal: null, error: failure }
        : { code: null, signal },
    );
  };
  const onSigint = () => stopFromSignal("SIGINT");
  const onSigterm = () => stopFromSignal("SIGTERM");
  const onSighup = () => stopFromSignal("SIGHUP");

  process.on("SIGINT", onSigint);
  process.on("SIGTERM", onSigterm);
  process.on("SIGHUP", onSighup);
  try {
    await listen(server, socketPath);
    if (process.platform !== "win32") chmodSync(socketPath, 0o600);
    if (session.stopping) return await session.completion;
    requireLifecycleAuthority(startupAuthority);
    await prepareInitialLaunch?.();
    if (session.stopping) return await session.completion;
    requireLifecycleAuthority(startupAuthority);
    const prepared = await prepareNextLaunch(startupAuthority);
    if (prepared.kind === "cancelled" || session.stopping) return await session.completion;
    requireLifecycleAuthority(startupAuthority);
    const frontend = await ensureFrontendReady(startupAuthority);
    if (frontend?.kind === "cancelled" || session.stopping) return await session.completion;
    requireLifecycleAuthority(startupAuthority);
    if (session.current && !session.current.launch.processGroup) {
      await retireOwnedLaunch(session.current);
      session.current = null;
      commitDescriptor(preparingDescriptor(), {
        authority: startupAuthority,
      });
    }
    requireLifecycleAuthority(startupAuthority);
    if (!session.current || await launchRetired(session.current)) {
      const previousLaunch = session.current?.launch ?? null;
      const initialCandidate = spawnAppCandidate(
        { command, args, spawnOptions },
        channel,
      );
      session.candidate = initialCandidate;
      let bound;
      try {
        bound = await bindOwnedAppCandidate(initialCandidate, () => {
          publishAppCandidate(
            initialCandidate,
            previousLaunch,
            startupAuthority,
          );
        });
        requireLifecycleAuthority(startupAuthority);
      } catch (error) {
        let failure = error;
        try {
          await retireOwnedLaunch(initialCandidate);
          if (session.candidate === initialCandidate) session.candidate = null;
        } catch (cleanupError) {
          failure = new Error(
            `${error.message}; initial candidate cleanup failed: ${cleanupError.message}`,
          );
          if (
            initialCandidate.launch &&
            initialCandidate.cleanupAuthority ===
              candidateCleanupAuthority.activationLease
          ) {
            try {
              publishAppCandidate(
                initialCandidate,
                previousLaunch,
                startupAuthority,
              );
            } catch (publicationError) {
              failure = new Error(
                `${failure.message}; cleanup obligation publication failed: ${publicationError.message}`,
              );
            }
          }
        }
        throw failure;
      }
      if (bound.kind === "cancelled") {
        return await session.completion;
      }
      await requireAdmittedFrontendReady(
        "initial candidate",
        startupAuthority,
      );
      const activation = await activateOwnedAppCandidate(initialCandidate);
      if (activation.kind === "cancelled") {
        return await session.completion;
      }
      requireLifecycleAuthority(startupAuthority);
      await requireAdmittedFrontendReady(
        "initial activation",
        startupAuthority,
      );
      await requireLaunchActive(
        initialCandidate,
        "initial candidate",
        startupAuthority,
      );
      session.current = initialCandidate;
      session.candidate = null;
      if (session.stopping) return await session.completion;
    }
    await requireAdmittedFrontendReady(
      "ready publication",
      startupAuthority,
    );
    await requireLaunchActive(session.current, "ready publication", startupAuthority);
    const activation = inheritedActivation
      ? {
          ...inheritedActivation,
          launch: session.current.launch,
          ...(session.frontendRecord?.launch
            ? { frontend: session.frontendRecord.launch }
            : {}),
          activatedAtMs: Date.now(),
        }
      : undefined;
    const ready = descriptorValue({
      state: "ready",
      launch: session.current.launch,
      frontend: session.frontendRecord?.launch ?? null,
      activation,
    });
    session.activated = true;
    try {
      commitDescriptor(ready, {
        authority: startupAuthority,
        publishedRecords: [session.current, session.frontendRecord],
      });
    } catch (error) {
      session.activated = false;
      throw error;
    }
    session.handoffCommitted = false;
    session.startupActive = false;
    const initial = session.current;
    if (initial.adopted) {
      monitorAdoptedLaunch(initial);
    } else {
      initial.exitPromise.then(async (outcome) => {
        const transition = session.activeTransition;
        if (transition) await transition.transaction;
        if (
          !initial.restarting &&
          session.current === initial &&
          !session.stopping
        ) {
          const observation = observeLifecycle("initial_launch_exit");
          finishFromLaunchExit(initial, outcome, observation);
        }
      });
    }
    monitorAdoptedFrontendExit(session.frontendRecord);
    return await session.completion;
  } catch (error) {
    if (session.stopping) return await session.completion;
    publishInheritedFailure(error, startupAuthority);
    publishHmuxStartupFailure(error, startupAuthority);
    throw error;
  } finally {
    enterStopping();
    const transition = session.activeTransition;
    if (transition) {
      try {
        await transition.transaction;
      } catch {}
    }
    if (session.activated && !session.handoffCommitted && session.published.state === "ready") {
      publishPreparingProjection({ authority: session.stopAuthority });
    }
    const settleRetirement = (record) =>
      settleOwnedLaunchRetirement(record, (error) => {
        session.retirementFailure = error;
      });
    if (
      session.current &&
      (session.activated || !session.current.adopted) &&
      !retainRecordForRecovery(session.current)
    ) {
      await settleRetirement(session.current);
    }
    if (session.candidate && !retainRecordForRecovery(session.candidate)) {
      await settleRetirement(session.candidate);
      session.candidate = null;
    }
    if (
      session.frontendCandidate &&
      !retainRecordForRecovery(session.frontendCandidate)
    ) {
      await settleRetirement(session.frontendCandidate);
      session.frontendCandidate = null;
    }
    if (
      session.frontendRecord &&
      (session.activated || !session.frontendRecord.adopted) &&
      !retainRecordForRecovery(session.frontendRecord)
    ) {
      await settleRetirement(session.frontendRecord);
    }
    await cleanup({
      preserveDescriptor: Boolean(
        session.retainPublishedRecordsOnExit ||
          session.handoffCommitted ||
          session.published.parentReloadFailure ||
          session.published.startupFailure ||
          (!session.activated && (session.current?.adopted || session.frontendRecord?.adopted)),
      ),
    });
    process.off("SIGINT", onSigint);
    process.off("SIGTERM", onSigterm);
    process.off("SIGHUP", onSighup);
  }
}
