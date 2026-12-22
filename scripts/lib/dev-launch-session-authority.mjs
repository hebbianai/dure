import { readFileSync } from "node:fs";
import {
  DEV_LAUNCH_PROCESS_GROUP_AUTHORITY_CAPABILITY,
  DEV_LAUNCH_SUPERVISOR_PROTOCOL_VERSION,
  DEV_LAUNCH_SUPERVISOR_SCHEMA_VERSION,
  MAX_RESTART_TRANSACTIONS,
  TERMINAL_RETENTION_GRACE_MS,
  descriptorOwnedLaunchIdentities,
  exactDescriptor,
  sameDevLaunchIdentity,
} from "./dev-launch-contract.mjs";
import {
  createDescriptor,
  readDescriptor,
  safeLstat,
  writeDescriptor,
} from "./dev-launch-client.mjs";
import {
  candidateCleanupAuthority,
  launchRetired,
  retireOwnedLaunch,
} from "./dev-launch-retirement.mjs";
import { sameFile } from "./dev-launch-descriptor-reclaim.mjs";
import {
  activateLaunchCandidate,
  bindAppCandidateRecord,
  spawnAppCandidate,
} from "./dev-launch-candidate-runtime.mjs";

export function createSupervisorSession(config) {
  const {
    home,
    worktreeRoot,
    channel,
    frontendAuthority,
    sourceGeneration,
    startupHmuxIdentity,
    inheritedHandoff,
    capability,
    supervisor,
    socketPath,
    baseCapabilities,
    descriptorPathname,
  } = config;
  const stopController = new AbortController();
  const restartTransactions = new Map();
  const ownedLaunchCancelled = Object.freeze({ kind: "cancelled" });
  const session = {
    ...config,
    stopController,
    restartTransactions,
    ownedLaunchCancelled,
    lifecycleEpoch: 0,
    activeTransition: null,
    stopping: false,
    stopAuthority: null,
    startupActive: true,
    published: undefined,
    current: null,
    frontendRecord: null,
    candidate: null,
    frontendCandidate: null,
    activated: false,
    handoffCommitted: Boolean(inheritedHandoff),
    retainPublishedRecordsOnExit: false,
    completionOutcome: null,
    retirementFailure: null,
    controlEndpointClose: undefined,
    completion: null,
    finish: null,
  };
  const descriptorCapabilities = (descriptor) => {
    const identities = descriptorOwnedLaunchIdentities(descriptor);
    return [
      ...baseCapabilities,
      ...(identities.length > 0 &&
      identities.every((identity) => identity.processGroup)
        ? [DEV_LAUNCH_PROCESS_GROUP_AUTHORITY_CAPABILITY]
        : []),
    ];
  };
  const inheritedActivation = inheritedHandoff
    ? {
        type: "parent_reload",
        requestId: inheritedHandoff.requestId,
        previousSupervisor: inheritedHandoff.previousSupervisor,
        previousLaunch: inheritedHandoff.previousLaunch,
        ...(inheritedHandoff.previousFrontend
          ? { previousFrontend: inheritedHandoff.previousFrontend }
          : {}),
        sourceGeneration: inheritedHandoff.targetSourceGeneration,
      }
    : undefined;
  const descriptorValue = ({
    state,
    launch,
    candidateLaunch,
    candidateFrontend,
    frontend,
    handoff,
    activation,
    socketPath: descriptorSocketPath = socketPath,
  }) => {
    const descriptor = {
      schemaVersion: DEV_LAUNCH_SUPERVISOR_SCHEMA_VERSION,
      protocolVersion: DEV_LAUNCH_SUPERVISOR_PROTOCOL_VERSION,
      state,
      worktreeRoot,
      channel,
      socketPath: descriptorSocketPath,
      capability,
      supervisor,
      launch,
      ...(candidateLaunch ? { candidateLaunch } : {}),
      ...(candidateFrontend ? { candidateFrontend } : {}),
      ...(frontendAuthority ? { frontend } : {}),
      ...(handoff ? { handoff } : {}),
      ...(sourceGeneration ? { sourceGeneration } : {}),
      ...(activation ? { activation } : {}),
      publishedAtMs: Date.now(),
    };
    return descriptor;
  };
  const lifecycleAuthorityBrand = Symbol("devLaunchLifecycleAuthority");
  const lifecycleAuthority = (kind, source = {}) =>
    Object.freeze({
      [lifecycleAuthorityBrand]: true,
      epoch: session.lifecycleEpoch,
      kind,
      ...source,
    });
  const startupAuthority = lifecycleAuthority("startup");
  const lifecycleAuthorityIsCurrent = (authority) => {
    if (
      authority?.[lifecycleAuthorityBrand] !== true ||
      authority.epoch !== session.lifecycleEpoch
    ) {
      return false;
    }
    if (authority.kind === "startup") {
      return session.startupActive && !session.stopping;
    }
    if (authority.kind === "transition") {
      return session.activeTransition?.authority === authority && !session.stopping;
    }
    if (authority.kind === "stop") {
      return session.stopAuthority === authority && session.stopping;
    }
    return (
      authority.kind === "observation" &&
      !session.stopping &&
      !session.activeTransition &&
      session.published === authority.published &&
      session.current === authority.current &&
      session.frontendRecord === authority.frontendRecord &&
      session.candidate === authority.candidate &&
      session.frontendCandidate === authority.frontendCandidate
    );
  };
  const requireLifecycleAuthority = (authority) => {
    if (!lifecycleAuthorityIsCurrent(authority)) {
      const error = new Error("dev launch lifecycle authority is stale");
      error.code = "DEV_LAUNCH_STALE_LIFECYCLE";
      throw error;
    }
  };
  const requireCanonicalDescriptorAuthority = ({ expectedSnapshot, claim }) => {
    const canonical = readDescriptor({ home, channel, worktreeRoot });
    if (expectedSnapshot) {
      const claimStat = claim ? safeLstat(claim.pathname) : null;
      if (
        canonical.source !== expectedSnapshot.source ||
        !sameFile(canonical.stat, expectedSnapshot.stat) ||
        (claim &&
          (!claimStat ||
            !sameFile(claimStat, claim.stat) ||
            !sameFile(claimStat, expectedSnapshot.stat) ||
            readFileSync(claim.pathname, "utf8") !== expectedSnapshot.source))
      ) {
        throw new Error(
          "dev launch supervisor lost canonical descriptor authority",
        );
      }
      return;
    }
    if (!sameDevLaunchIdentity(canonical.value.supervisor, supervisor)) {
      throw new Error(
        "dev launch supervisor lost canonical descriptor authority",
      );
    }
  };
  const commitDescriptor = (
    next,
    {
      authority,
      create = false,
      expectedSnapshot,
      claim,
      publishedRecords = [],
    } = {},
  ) => {
    requireLifecycleAuthority(authority);
    const normalized = {
      ...next,
      capabilities: descriptorCapabilities(next),
    };
    exactDescriptor(normalized, { channel, worktreeRoot });
    if (create) {
      createDescriptor(descriptorPathname, normalized);
    } else {
      requireCanonicalDescriptorAuthority({ expectedSnapshot, claim });
      writeDescriptor(descriptorPathname, normalized);
    }
    const identities = descriptorOwnedLaunchIdentities(normalized);
    for (const record of publishedRecords) {
      if (
        record?.launch &&
        identities.some((identity) =>
          sameDevLaunchIdentity(record.launch, identity),
        )
      ) {
        record.cleanupAuthority = candidateCleanupAuthority.publishedIdentity;
      }
    }
    session.published = normalized;
    return normalized;
  };
  const publishRecoveryClaimant = (
    {
      launch,
      candidateLaunch,
      candidateFrontend,
      frontend: claimedFrontend,
      socketPath: claimedSocketPath,
    },
    { claim, snapshot },
  ) => {
    const next = descriptorValue({
      state: "preparing",
      launch,
      candidateLaunch,
      candidateFrontend,
      frontend: claimedFrontend,
      socketPath: claimedSocketPath,
    });
    commitDescriptor(next, {
      authority: startupAuthority,
      claim,
      expectedSnapshot: snapshot,
    });
  };
  const preparingDescriptor = () => descriptorValue({
    state: "preparing",
    launch: session.current?.launch ?? null,
    frontend: session.frontendRecord?.launch ?? null,
    activation: inheritedActivation,
  });
  const beginTransition = (kind, operation) => {
    if (session.activeTransition) {
      throw new Error("dev launch lifecycle transition is already active");
    }
    session.lifecycleEpoch += 1;
    session.startupActive = false;
    const authority = lifecycleAuthority("transition", { transition: kind });
    const transition = { authority, transaction: null };
    session.activeTransition = transition;
    const transaction = Promise.resolve().then(() => operation(authority));
    transition.transaction = transaction;
    const clear = () => {
      if (session.activeTransition === transition) session.activeTransition = null;
    };
    transaction.then(clear, clear);
    return transaction;
  };
  const observeLifecycle = (kind) => {
    if (session.stopping || session.activeTransition) {
      throw new Error("dev launch lifecycle is transitioning");
    }
    return lifecycleAuthority("observation", {
      observation: kind,
      published: session.published,
      current: session.current,
      frontendRecord: session.frontendRecord,
      candidate: session.candidate,
      frontendCandidate: session.frontendCandidate,
    });
  };
  const enterStopping = () => {
    if (session.stopAuthority) return session.stopAuthority;
    session.lifecycleEpoch += 1;
    session.startupActive = false;
    session.stopping = true;
    session.stopAuthority = lifecycleAuthority("stop");
    return session.stopAuthority;
  };
  const rememberRestartTransaction = (requestId, response) => {
    let transaction = restartTransactions.get(requestId);
    if (!transaction) {
      while (restartTransactions.size >= MAX_RESTART_TRANSACTIONS) {
        const evictedRequestId = restartTransactions.keys().next().value;
        const evicted = restartTransactions.get(evictedRequestId);
        restartTransactions.delete(evictedRequestId);
        evicted?.finishObservation?.();
      }
      transaction = { response, finishObservation: null };
      restartTransactions.set(requestId, transaction);
    } else {
      transaction.response = response;
    }
    return transaction;
  };
  const pendingRestart = (
    requestId,
    previousLaunch,
    previousFrontend,
    phase,
  ) => ({
    schemaVersion: DEV_LAUNCH_SUPERVISOR_SCHEMA_VERSION,
    protocolVersion: DEV_LAUNCH_SUPERVISOR_PROTOCOL_VERSION,
    type: "restart_pending",
    requestId,
    worktreeRoot,
    channel,
    supervisor,
    previousLaunch,
    ...(previousFrontend ? { previousFrontend } : {}),
    phase,
  });
  const waitForTerminalObservation = (requestId) =>
    new Promise((resolve) => {
      const transaction = restartTransactions.get(requestId);
      if (!transaction) {
        throw new Error("dev launch restart transaction was not retained");
      }
      let settled = false;
      const finish = () => {
        if (settled) return;
        settled = true;
        clearTimeout(timer);
        if (transaction.finishObservation === finish) {
          transaction.finishObservation = null;
        }
        resolve();
      };
      const timer = setTimeout(finish, TERMINAL_RETENTION_GRACE_MS);
      transaction.finishObservation = finish;
    });
  const hasUnobservedTerminalRestart = () =>
    [...restartTransactions.values()].some(
      (transaction) => typeof transaction.finishObservation === "function",
    );
  const descriptorRetainsRecord = (record) =>
    session.retainPublishedRecordsOnExit &&
    record?.launch &&
    [
      session.published.launch,
      session.published.candidateLaunch,
      session.published.frontend,
      session.published.candidateFrontend,
    ].some(
      (identity) =>
        identity && sameDevLaunchIdentity(record.launch, identity),
    );
  const retainRecordForRecovery = (record) => {
    if (!descriptorRetainsRecord(record)) return false;
    if (!record.adopted) {
      if (record.child.connected) record.child.disconnect();
      record.child.unref();
    }
    return true;
  };
  const pendingFailureDescriptor = () => {
    const pendingLaunch =
      session.candidate?.launch ??
      (!session.activated && session.current && !session.current.adopted
        ? session.current.launch
        : session.published.candidateLaunch);
    const pendingFrontend =
      session.frontendCandidate?.launch ?? session.published.candidateFrontend;
    return descriptorValue({
      state: "preparing",
      launch: null,
      candidateLaunch: pendingLaunch,
      candidateFrontend: pendingFrontend,
      frontend: session.frontendRecord?.launch ?? session.published.frontend ?? null,
      activation: session.published.activation,
    });
  };
  const publishInheritedFailure = (error, authority) => {
    if (!inheritedHandoff) return;
    session.handoffCommitted = true;
    const next = {
      ...pendingFailureDescriptor(),
      parentReloadFailure: {
        type: "parent_reload_failure",
        requestId: inheritedHandoff.requestId,
        targetSupervisorGeneration:
          inheritedHandoff.targetSupervisorGeneration,
        targetSourceGeneration: inheritedHandoff.targetSourceGeneration,
        destructiveBoundaryCrossed: true,
        reason: error.message,
        failedAtMs: Date.now(),
      },
      publishedAtMs: Date.now(),
    };
    commitDescriptor(next, {
      authority,
      publishedRecords: [session.candidate, session.current, session.frontendCandidate],
    });
  };
  const publishHmuxStartupFailure = (error, authority) => {
    if (
      !startupHmuxIdentity ||
      sourceGeneration === undefined ||
      inheritedHandoff
    ) {
      return;
    }
    const reason = String(error?.message ?? error)
      .replaceAll("\0", "�")
      .slice(0, 4_096) || "unknown startup failure";
    const next = {
      ...pendingFailureDescriptor(),
      startupFailure: {
        type: "startup_failure",
        hmux: startupHmuxIdentity,
        reason,
        failedAtMs: Date.now(),
      },
      publishedAtMs: Date.now(),
    };
    commitDescriptor(next, {
      authority,
      publishedRecords: [session.candidate, session.current, session.frontendCandidate],
    });
  };
  session.completion = new Promise((resolve) => {
    session.finish = (outcome) => {
      if (session.completionOutcome) return;
      session.completionOutcome = outcome;
      resolve(outcome);
    };
  });
  const raceOwnedLaunchWithStop = (operation) => {
    const { signal } = stopController;
    return new Promise((resolve, reject) => {
      let aborted = false;
      let settled = false;
      const removeAbortListener = () => {
        signal.removeEventListener("abort", onAbort);
      };
      const claimOperationSettlement = () => {
        if (aborted || settled) return false;
        settled = true;
        removeAbortListener();
        return true;
      };
      const onAbort = () => {
        if (aborted || settled) return;
        aborted = true;
        removeAbortListener();
        resolve(ownedLaunchCancelled);
      };
      if (signal.aborted) onAbort();
      else signal.addEventListener("abort", onAbort, { once: true });
      Promise.resolve(operation).then(
        (value) => {
          if (claimOperationSettlement()) {
            resolve({ kind: "completed", value });
          }
        },
        (error) => {
          if (claimOperationSettlement()) reject(error);
        },
      );
    });
  };
  const bindOwnedAppCandidate = (record, onIdentityBound) =>
    raceOwnedLaunchWithStop(bindAppCandidateRecord(record, onIdentityBound));
  const activateOwnedAppCandidate = (record) =>
    raceOwnedLaunchWithStop(activateLaunchCandidate(record, channel));
  const publishAppCandidate = (record, previousLaunch, authority) => {
    const next = descriptorValue({
      state: "preparing",
      launch: previousLaunch,
      candidateLaunch: record.launch,
      frontend: session.frontendRecord?.launch ?? null,
      activation: session.published.activation,
    });
    commitDescriptor(next, { authority, publishedRecords: [record] });
  };
  const publishRuntimeSnapshot = async ({
    authority,
    candidateFrontend,
    frontendReady = true,
  } = {}) => {
    const next = descriptorValue({
      state:
        session.activated && frontendReady && session.current && !await launchRetired(session.current)
          ? "ready"
          : "preparing",
      launch: session.current?.launch ?? null,
      candidateFrontend,
      frontend: session.frontendRecord?.launch ?? null,
      activation: session.published.activation,
    });
    commitDescriptor(next, {
      authority,
      publishedRecords: [session.frontendCandidate],
    });
  };
  const runOwnedPreparation = async (prerequisite, authority) => {
    if (
      prerequisite.timeoutMs !== undefined &&
      (!Number.isSafeInteger(prerequisite.timeoutMs) ||
        prerequisite.timeoutMs < 1)
    ) {
      throw new Error("dev launch prerequisite timeout is invalid");
    }
    const record = spawnAppCandidate(prerequisite, channel);
    session.candidate = record;
    let candidatePublished = false;
    let failure;
    let outcome = null;
    let cancelled = false;
    let timeout;
    try {
      const binding = await bindOwnedAppCandidate(record, () => {
        publishAppCandidate(
          record,
          session.current?.launch ?? null,
          authority,
        );
        candidatePublished = true;
      });
      if (binding.kind === "cancelled") {
        cancelled = true;
      } else {
        requireLifecycleAuthority(authority);
        const execution = (async () => {
          const activation = await activateOwnedAppCandidate(record);
          if (activation.kind === "cancelled") return ownedLaunchCancelled;
          if (activation.value.kind === "exited") {
            return { kind: "completed", value: activation.value.outcome };
          }
          return raceOwnedLaunchWithStop(record.exitPromise);
        })();
        const executionResult = prerequisite.timeoutMs === undefined
          ? await execution
          : await Promise.race([
              execution,
              new Promise((_, reject) => {
                timeout = setTimeout(
                  () => reject(new Error("dev launch prerequisite timed out")),
                  prerequisite.timeoutMs,
                );
              }),
            ]);
        if (executionResult.kind === "cancelled") cancelled = true;
        else outcome = executionResult.value;
      }
    } catch (error) {
      if (session.stopping) cancelled = true;
      else failure = error;
    } finally {
      if (timeout) clearTimeout(timeout);
    }
    try {
      await retireOwnedLaunch(record);
      if (!await launchRetired(record)) {
        throw new Error(
          "dev launch prerequisite left its process group alive",
        );
      }
    } catch (cleanupError) {
      if (failure) {
        throw new Error(
          `${failure.message}; prerequisite cleanup failed: ${cleanupError.message}`,
          { cause: cleanupError },
        );
      }
      throw cleanupError;
    }
    if (!session.stopping && session.candidate === record) {
      session.candidate = null;
      try {
        if (candidatePublished) {
          await publishRuntimeSnapshot({ authority });
        }
      } catch (publicationError) {
        session.candidate = record;
        if (failure) {
          throw new Error(
            `${failure.message}; prerequisite retirement publication failed: ${publicationError.message}`,
            { cause: publicationError },
          );
        }
        throw publicationError;
      }
    }
    if (failure) throw failure;
    if (cancelled || session.stopping) return ownedLaunchCancelled;
    if (outcome.signal || outcome.code !== 0) {
      throw new Error(
        outcome.signal
          ? `dev launch prerequisite exited from signal ${outcome.signal}`
          : `dev launch prerequisite exited with code ${outcome.code ?? 1}`,
      );
    }
    return { kind: "completed" };
  };

  const publishPreparingProjection = ({
    authority,
    launch = session.current?.launch ?? null,
    frontend = session.frontendRecord?.launch ?? null,
  } = {}) => {
    const next = {
      ...descriptorValue({
        state: "preparing",
        launch,
        candidateLaunch: session.candidate?.launch,
        candidateFrontend: session.frontendCandidate?.launch,
        frontend,
        activation: session.published.activation,
      }),
      ...(session.published.parentReloadFailure
        ? { parentReloadFailure: session.published.parentReloadFailure }
        : {}),
    };
    commitDescriptor(next, {
      authority,
      publishedRecords: [session.candidate, session.frontendCandidate],
    });
  };
  const projectPreparingFailure = (error, authority) => {
    try {
      publishPreparingProjection({ authority });
      return error;
    } catch (publicationError) {
      return new Error(
        `${error.message}; preparing projection failed: ${publicationError.message}`,
      );
    }
  };
  const finishFromLaunchExit = (record, outcome, authority) => {
    try {
      publishPreparingProjection({ authority, launch: record.launch });
      session.finish(outcome);
    } catch (error) {
      session.finish({ code: 1, signal: null, error });
    }
  };
  const projectFrontendFailure = (record, authority) => {
    if (
      session.frontendRecord !== record ||
      record.restarting ||
      session.stopping ||
      session.activeTransition ||
      session.published.state !== "ready"
    ) {
      return;
    }
    publishPreparingProjection({ authority });
  };
  Object.assign(session, {
    inheritedActivation,
    descriptorCapabilities,
    descriptorValue,
    lifecycleAuthority,
    startupAuthority,
    lifecycleAuthorityIsCurrent,
    requireLifecycleAuthority,
    requireCanonicalDescriptorAuthority,
    commitDescriptor,
    publishRecoveryClaimant,
    preparingDescriptor,
    beginTransition,
    observeLifecycle,
    enterStopping,
    rememberRestartTransaction,
    pendingRestart,
    waitForTerminalObservation,
    hasUnobservedTerminalRestart,
    descriptorRetainsRecord,
    retainRecordForRecovery,
    pendingFailureDescriptor,
    publishInheritedFailure,
    publishHmuxStartupFailure,
    raceOwnedLaunchWithStop,
    bindOwnedAppCandidate,
    activateOwnedAppCandidate,
    publishAppCandidate,
    publishRuntimeSnapshot,
    runOwnedPreparation,
    publishPreparingProjection,
    projectPreparingFailure,
    finishFromLaunchExit,
    projectFrontendFailure,
  });
  return session;
}
