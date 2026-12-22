import { CHILD_IDENTITY_TIMEOUT_MS } from "./dev-launch-contract.mjs";
import { delay } from "./dev-launch-client.mjs";
import {
  candidateCleanupAuthority,
  launchRetired,
  launchRuntimeState,
  retireOwnedLaunch,
  waitForLaunchRetirement,
} from "./dev-launch-retirement.mjs";
import {
  frontendReady,
  frontendReusable,
  observeAdoptedRuntime,
} from "./dev-launch-descriptor-reclaim.mjs";
import {
  activateFrontendRecord,
  bindFrontendRecord,
  spawnFrontendRecord,
} from "./dev-launch-candidate-runtime.mjs";

export function createFrontendMonitor(session) {
  const {
    channel,
    frontendAuthority,
    prepareLaunch,
    ownedLaunchCancelled,
    lifecycleAuthorityIsCurrent,
    requireLifecycleAuthority,
    observeLifecycle,
    enterStopping,
    raceOwnedLaunchWithStop,
    publishRuntimeSnapshot,
    runOwnedPreparation,
    publishPreparingProjection,
    projectPreparingFailure,
    projectFrontendFailure,
  } = session;
  const watchFrontendExit = (record) => {
    if (record.adopted) return;
    record.exitPromise.then(async () => {
      try {
        while (
          !session.stopping &&
          session.frontendRecord === record &&
          !record.restarting
        ) {
          const transition = session.activeTransition;
          if (transition) {
            await transition.transaction.catch(() => {});
            continue;
          }
          if (session.published.state !== "ready") return;
          const authority = observeLifecycle("frontend_exit");
          projectFrontendFailure(record, authority);
          return;
        }
      } catch (error) {
        if (error?.code === "DEV_LAUNCH_STALE_LIFECYCLE") return;
        enterStopping();
        session.finish({ code: 1, signal: null, error });
      }
    });
  };
  const monitorAdoptedFrontendExit = (record) => {
    if (!record?.adopted) return;
    const monitor = async () => {
      while (!session.stopping && session.frontendRecord === record) {
        await delay(250);
        if (session.stopping || session.frontendRecord !== record || record.restarting) return;
        const transition = session.activeTransition;
        if (transition) {
          await transition.transaction.catch(() => {});
          continue;
        }
        if (session.published.state !== "ready") return;
        const authority = observeLifecycle("adopted_frontend_exit");
        const liveness = await observeAdoptedRuntime(record, "frontend");
        if (!lifecycleAuthorityIsCurrent(authority)) continue;
        if (liveness === "active" || liveness === "unknown") continue;
        projectFrontendFailure(record, authority);
        return;
      }
    };
    monitor().catch((error) => {
      if (
        !session.stopping &&
        !session.activeTransition &&
        session.frontendRecord === record &&
        session.published.state === "ready"
      ) {
        const authority = observeLifecycle("adopted_frontend_monitor_failure");
        session.finish({
          code: 1,
          signal: null,
          error: projectPreparingFailure(error, authority),
        });
      }
    });
  };
  const monitorAdoptedLaunch = (record) => {
    if (!record?.adopted) return;
    const monitor = async () => {
      while (!session.stopping && session.current === record) {
        await delay(250);
        if (session.stopping || session.current !== record || record.restarting) return;
        if (session.activeTransition) continue;
        const authority = observeLifecycle("adopted_launch_exit");
        const liveness = await observeAdoptedRuntime(record, "launch");
        if (liveness === "active" || liveness === "unknown") continue;
        if (!lifecycleAuthorityIsCurrent(authority)) continue;
        try {
          publishPreparingProjection({
            authority,
            launch: record.launch,
          });
          session.finish({ code: 1, signal: null });
        } catch (error) {
          session.finish({ code: 1, signal: null, error });
        }
        return;
      }
    };
    monitor().catch((error) => {
      if (!session.stopping && !session.activeTransition && session.current === record) {
        const authority = observeLifecycle("adopted_launch_monitor_failure");
        session.finish({
          code: 1,
          signal: null,
          error: projectPreparingFailure(error, authority),
        });
      }
    });
  };
  const requireAdmittedFrontendReady = async (label, authority) => {
    requireLifecycleAuthority(authority);
    if (!frontendAuthority) return;
    const admitted = session.frontendRecord;
    const ready = admitted &&
      await frontendReady(frontendAuthority, admitted.launch);
    requireLifecycleAuthority(authority);
    if (!ready || session.frontendRecord !== admitted) {
      throw new Error(`dev launch ${label} lost its admitted frontend generation`);
    }
  };
  const requireLaunchActive = async (record, label, authority) => {
    requireLifecycleAuthority(authority);
    const launch = record?.launch;
    const runtimeState = launch
      ? await launchRuntimeState(launch, label)
      : "stale";
    requireLifecycleAuthority(authority);
    if (
      !record ||
      record.exited ||
      record.launch !== launch ||
      runtimeState !== "active"
    ) {
      throw new Error(`dev launch ${label} exited before authority commit`);
    }
  };
  const ensureFrontendReady = async (authority) => {
    requireLifecycleAuthority(authority);
    if (!frontendAuthority) return;
    const previous = session.frontendRecord;
    if (previous) {
      const previousReusable = previous.launch.processGroup
        ? await frontendReusable(frontendAuthority, previous.launch)
        : false;
      requireLifecycleAuthority(authority);
      if (previousReusable) return;
    }
    const bindCandidate = async (record) => {
      session.frontendCandidate = record;
      let candidatePublished = false;
      try {
        const binding = await raceOwnedLaunchWithStop(
          bindFrontendRecord(record, async () => {
            await publishRuntimeSnapshot({
              authority,
              candidateFrontend: record.launch,
              frontendReady: false,
            });
            candidatePublished = true;
          }),
        );
        if (binding.kind === "cancelled") return ownedLaunchCancelled;
        requireLifecycleAuthority(authority);
        return { kind: "completed" };
      } catch (error) {
        if (session.stopping) return ownedLaunchCancelled;
        let retired = false;
        try {
          if (error.code === "DEV_FRONTEND_PORT_CONFLICT") {
            await waitForLaunchRetirement(
              record,
              CHILD_IDENTITY_TIMEOUT_MS,
            );
          }
          await retireOwnedLaunch(record);
          retired = true;
        } catch (cleanupError) {
          let failure = new Error(
            `dev launch frontend failed before readiness: ${error.message}; cleanup failed: ${cleanupError.message}`,
          );
          if (
            !candidatePublished &&
            record.launch &&
            record.cleanupAuthority === candidateCleanupAuthority.activationLease
          ) {
            try {
              await publishRuntimeSnapshot({
                authority,
                candidateFrontend: record.launch,
                frontendReady: false,
              });
              candidatePublished = true;
            } catch (publicationError) {
              failure = new Error(
                `${failure.message}; cleanup obligation publication failed: ${publicationError.message}`,
              );
            }
          }
          failure.cleanupUnproven = true;
          failure.mustStop = true;
          throw failure;
        }
        if (retired) {
          if (session.frontendCandidate === record) session.frontendCandidate = null;
          if (candidatePublished) {
            await publishRuntimeSnapshot({
              authority,
              frontendReady: false,
            });
          }
        }
        throw error;
      }
    };
    let replacement = spawnFrontendRecord(frontendAuthority, channel);
    try {
      const binding = await bindCandidate(replacement);
      if (binding.kind === "cancelled") return ownedLaunchCancelled;
      requireLifecycleAuthority(authority);
    } catch (error) {
      if (error.cleanupUnproven) throw error;
      const previousIsActive =
        previous &&
        session.frontendRecord === previous &&
        !previous.exited &&
        !previous.restarting &&
        await launchRuntimeState(previous.launch, "frontend") === "active";
      requireLifecycleAuthority(authority);
      if (error.code !== "DEV_FRONTEND_PORT_CONFLICT") {
        if (previousIsActive) {
          await publishRuntimeSnapshot({ authority });
        }
        throw new Error(
          `dev launch frontend failed before readiness: ${error.message}`,
        );
      }
      if (!previous || !previousIsActive) {
        throw new Error(
          `dev launch frontend failed before readiness: ${error.message}`,
        );
      }
      if (await frontendReusable(frontendAuthority, previous.launch)) {
        requireLifecycleAuthority(authority);
        await publishRuntimeSnapshot({ authority });
        return;
      }
      requireLifecycleAuthority(authority);
      try {
        await retireOwnedLaunch(previous);
      } catch (cleanupError) {
        throw new Error(
          `dev launch frontend port convergence could not retire its exact predecessor: ${cleanupError.message}`,
        );
      }
      requireLifecycleAuthority(authority);
      await publishRuntimeSnapshot({ authority, frontendReady: false });
      replacement = spawnFrontendRecord(frontendAuthority, channel);
      try {
        const binding = await bindCandidate(replacement);
        if (binding.kind === "cancelled") return ownedLaunchCancelled;
        requireLifecycleAuthority(authority);
      } catch (convergenceError) {
        const failure = new Error(
          `dev launch frontend failed after exact port-owner convergence: ${convergenceError.message}`,
        );
        failure.cleanupUnproven = convergenceError.cleanupUnproven;
        failure.mustStop = convergenceError.mustStop;
        throw failure;
      }
    }

    if (
      previous &&
      session.frontendRecord === previous &&
      !await launchRetired(previous)
    ) {
      requireLifecycleAuthority(authority);
      try {
        await retireOwnedLaunch(previous);
        requireLifecycleAuthority(authority);
      } catch (error) {
        try {
          await retireOwnedLaunch(replacement);
          session.frontendCandidate = null;
          await publishRuntimeSnapshot({ authority, frontendReady: false });
        } catch (cleanupError) {
          const failure = new Error(
            `dev launch frontend replacement could not retire its predecessor: ${error.message}; replacement cleanup failed: ${cleanupError.message}`,
          );
          failure.cleanupUnproven = true;
          failure.mustStop = true;
          throw failure;
        }
        throw new Error(
          `dev launch frontend replacement could not retire its predecessor: ${error.message}`,
        );
      }
    }
    let candidatePublished = false;
    const admittedFrontend = session.frontendRecord;
    try {
      await publishRuntimeSnapshot({
        authority,
        candidateFrontend: replacement.launch,
        frontendReady: false,
      });
      candidatePublished = true;
      const activation = await raceOwnedLaunchWithStop(
        activateFrontendRecord(replacement, channel),
      );
      if (activation.kind === "cancelled") return ownedLaunchCancelled;
      requireLifecycleAuthority(authority);
      const replacementReady = await frontendReady(
        frontendAuthority,
        replacement.launch,
      );
      requireLifecycleAuthority(authority);
      if (!replacementReady) {
        throw new Error(
          "dev launch frontend lost exact readiness during activation",
        );
      }
      session.frontendRecord = replacement;
      await publishRuntimeSnapshot({ authority });
    } catch (error) {
      if (session.stopping) return ownedLaunchCancelled;
      let failure = error;
      let replacementRetired = false;
      session.frontendRecord = admittedFrontend;
      try {
        await retireOwnedLaunch(replacement);
        replacementRetired = true;
      } catch (cleanupError) {
        failure = new Error(
          `${error.message}; cleanup failed: ${cleanupError.message}`,
        );
        failure.cleanupUnproven = true;
        failure.mustStop = true;
      }
      if (replacementRetired) {
        if (session.frontendCandidate === replacement) session.frontendCandidate = null;
      }
      if (candidatePublished && replacementRetired) {
        try {
          await publishRuntimeSnapshot({
            authority,
            frontendReady: false,
          });
        } catch (publicationError) {
          failure = new Error(
            `${failure.message}; failure publication failed: ${publicationError.message}`,
          );
        }
      }
      const activationFailure = new Error(
        `dev launch frontend failed before activation: ${failure.message}`,
      );
      activationFailure.cleanupUnproven = failure.cleanupUnproven;
      activationFailure.mustStop = failure.mustStop;
      throw activationFailure;
    }
    session.frontendCandidate = null;
    watchFrontendExit(replacement);
    return { kind: "completed" };
  };


  const restartSettlementDeadlineError = () =>
    new Error(
      "dev launch restart settlement deadline expired before predecessor retirement",
    );
  const requireRestartSettlementDeadline = (deadlineMs) => {
    if (Date.now() >= deadlineMs) throw restartSettlementDeadlineError();
  };
  const prepareNextLaunch = async (authority, settlementDeadlineMs) => {
    const prerequisites = Array.isArray(prepareLaunch)
      ? prepareLaunch
      : prepareLaunch
        ? [prepareLaunch]
        : [];
    for (const prerequisite of prerequisites) {
      if (
        settlementDeadlineMs !== undefined &&
        prerequisite.timeoutMs !== undefined &&
        (!Number.isSafeInteger(prerequisite.timeoutMs) ||
          prerequisite.timeoutMs < 1)
      ) {
        throw new Error("dev launch prerequisite timeout is invalid");
      }
      let boundedBySettlement = false;
      let boundedPrerequisite = prerequisite;
      if (settlementDeadlineMs !== undefined) {
        const remainingMs = settlementDeadlineMs - Date.now();
        if (remainingMs <= 0) throw restartSettlementDeadlineError();
        boundedBySettlement =
          prerequisite.timeoutMs === undefined ||
          remainingMs < prerequisite.timeoutMs;
        if (boundedBySettlement) {
          boundedPrerequisite = {
            ...prerequisite,
            timeoutMs: remainingMs,
          };
        }
      }
      try {
        const prepared = await runOwnedPreparation(
          boundedPrerequisite,
          authority,
        );
        if (prepared.kind === "cancelled") return ownedLaunchCancelled;
      } catch (error) {
        if (
          boundedBySettlement &&
          error?.message === "dev launch prerequisite timed out"
        ) {
          throw restartSettlementDeadlineError();
        }
        throw error;
      }
      if (settlementDeadlineMs !== undefined) {
        requireRestartSettlementDeadline(settlementDeadlineMs);
      }
    }
    return { kind: "completed" };
  };
  return {
    watchFrontendExit,
    monitorAdoptedFrontendExit,
    monitorAdoptedLaunch,
    requireAdmittedFrontendReady,
    requireLaunchActive,
    ensureFrontendReady,
    restartSettlementDeadlineError,
    requireRestartSettlementDeadline,
    prepareNextLaunch,
  };
}
