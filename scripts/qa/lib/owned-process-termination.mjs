import {
  observeCurrentUserProcessIdentities,
  observeProcessMembers,
  signalProcessGenerationSync,
} from "../../lib/process-identity.mjs";
import { retireExactLeaderProcessGroup } from "../../lib/process-group-authority.mjs";
import {
  identityOwnedRelations,
  terminateIdentityOwnedTree,
} from "./owned-process-identity-recovery.mjs";
import { qaEnvironmentValue } from "./qa-environment.mjs";
import {
  DEFAULT_KILL_GRACE_MS,
  DEFAULT_TERM_GRACE_MS,
  LIVENESS_WITNESS_FD,
  MAX_FREEZE_PASSES,
  OWNED_PROCESS_GROUP_ERROR,
  OwnedProcessCleanupHandoffError,
  POLL_INTERVAL_MS,
  STARTUP_HANDSHAKE_WAIT_MS,
  canonicalPids,
  classifyOwnedProcess,
  cleanupHandoffSnapshotPath,
  exactGenerationIsLive,
  exactOwnedProcessIdentity,
  exactProcessControllerForDescriptor,
  gracePeriods,
  kernelStartMarker,
  observationMembers,
  ownedProcessClosure,
  processIsStopped,
  signalExactProcess,
  sleep,
  writeAtomicJson,
} from "./owned-process-kernel-identity.mjs";
import {
  classifyIdentityOnlyProcessChains,
  readFrozenProcessTree,
  readFrozenTerminationRequest,
  readOwnershipLedger,
  readOwnershipLedgerSnapshot,
  removeOwnershipLedgerDeltas,
  writeOwnershipLedger,
} from "./owned-process-ledger.mjs";
import {
  readOwnedProcessGroup,
  removeOwnedDescriptor,
} from "./owned-process-descriptor.mjs";
import {
  exactTerminationOrder,
  freezeOwnedProcessTree,
  waitForExactKernelGenerationRunning,
  waitForExactKernelGenerationsExit,
  waitForExactProcessExit,
} from "./owned-process-freeze.mjs";

function assertCleanupHandoffProcessAuthority(descriptor, processes) {
  const unauthorized = processes.filter(
    (expected) => expected.groupId !== descriptor.groupId,
  );
  if (
    unauthorized.length > 0 &&
    descriptor.terminateDetachedOwnedGenerations !== true
  ) {
    throw new Error(
      `${OWNED_PROCESS_GROUP_ERROR}: cleanup handoff cannot own detached generations: ` +
        unauthorized.map(({ pid }) => pid).join(","),
    );
  }
  return processes;
}

export function cleanupHandoffProcesses(descriptor, processes, processController) {
  return assertCleanupHandoffProcessAuthority(
    descriptor,
    [...processes].filter((expected) =>
      exactGenerationIsLive(
        expected,
        processController,
      ),
    ),
  );
}

export async function observeFrozenOwnedProcessTree(
  descriptor,
  frozen,
  observeMembers = observeProcessMembers,
  ownedProcesses,
) {
  const allowsDetachedExactSignals =
    descriptor.terminateDetachedOwnedGenerations === true;
  const requestedPids = canonicalPids(
    [...frozen.processes, ...(ownedProcesses ?? [])].map(({ pid }) => pid),
  );
  const members = observationMembers(
    await observeMembers(
      { kind: "point", pids: requestedPids },
      { timeoutMs: STARTUP_HANDSHAKE_WAIT_MS },
    ),
    { kind: "point", requestedPids },
    "frozen process observation",
  );
  const live = frozen.processes.flatMap((expected) => {
    const member = classifyOwnedProcess(
      expected,
      members,
      "frozen process termination",
    ).member;
    return member ? [{ expected, member }] : [];
  });
  if (ownedProcesses) {
    const leader = classifyOwnedProcess(
      {
        kernelStartMarker: descriptor.leaderKernelStartMarker,
        pid: descriptor.leaderPid,
        startMarker: descriptor.leaderStartMarker,
      },
      members,
      "frozen command leader",
    );
    const owned = ownedProcessClosure(
      descriptor.groupId,
      members,
      ownedProcesses,
      { seedProcessGroup: leader.kind === "current" },
    );
    const ownedPids = new Set(owned.map(({ pid }) => pid));
    const requested = new Set(live.map(({ member }) => member.pid));
    if (
      requested.size !== ownedPids.size ||
      [...requested].some((pid) => !ownedPids.has(pid))
    ) {
      throw new Error(
        `${OWNED_PROCESS_GROUP_ERROR}: frozen command does not match current owned targets`,
      );
    }
  }
  if (live.length === 0) return live;
  const detached = live.filter(
    ({ member }) => member.groupId !== descriptor.groupId,
  );
  if (detached.length > 0 && !allowsDetachedExactSignals) {
    throw new Error(
      `${OWNED_PROCESS_GROUP_ERROR}: refusing exact KILL for detached ` +
        `owned processes without kernel containment: ` +
        detached.map(({ member }) => member.pid).join(","),
    );
  }
  if (
    !live.every(({ member }) => {
      return (
        processIsStopped(member) &&
        (allowsDetachedExactSignals ||
          member.groupId === descriptor.groupId)
      );
    })
  ) {
    throw new Error(
      `${OWNED_PROCESS_GROUP_ERROR}: owned group changed after its frozen snapshot`,
    );
  }
  return live;
}

export async function terminateFrozenOwnedProcessTree(
  descriptor,
  frozen,
  environment = process.env,
  {
    observeMembers = observeProcessMembers,
    ownedProcesses,
    processController: injectedProcessController,
    signalExact = signalExactProcess,
    waitForExit = waitForExactProcessExit,
  } = {},
) {
  const { killGraceMs } = gracePeriods(environment);
  const processController =
    injectedProcessController ??
    exactProcessControllerForDescriptor(descriptor.descriptorPath);
  const live = await observeFrozenOwnedProcessTree(
    descriptor,
    frozen,
    observeMembers,
    ownedProcesses,
  );
  if (live.length === 0) return;
  // The observation above proved every target stopped; each signal revalidates its
  // exact generation at the native boundary. Keep the leader until last so its
  // supervisor cannot race the remaining cleanup.
  const byPid = new Map(
    live.map(({ expected, member }) => [expected.pid, member]),
  );
  const targets = live.map(({ expected }) => expected);
  for (const expected of exactTerminationOrder(
    targets,
    descriptor.leaderPid,
  )) {
    signalExact(expected, "SIGKILL", {
      member: byPid.get(expected.pid),
      signalGeneration: processController.signalGeneration,
    });
  }
  const useKernelGenerationWait =
    waitForExit === waitForExactProcessExit;
  const surviving = useKernelGenerationWait
    ? await waitForExactKernelGenerationsExit(
        targets,
        killGraceMs,
        processController,
      )
    : await waitForExit(targets, killGraceMs);
  if (surviving.length > 0) {
    throw new Error(
      `${OWNED_PROCESS_GROUP_ERROR}: exact owned processes survived SIGKILL: ` +
        surviving.map(({ pid }) => pid).join(","),
    );
  }
}

export async function terminateOwnedProcessGroup(
  exactLeader,
  {
    environment = process.env,
    timeoutMs,
  } = {},
) {
  const { killGraceMs, termGraceMs } = gracePeriods(environment);
  if (
    timeoutMs !== undefined &&
    (!Number.isSafeInteger(timeoutMs) || timeoutMs < 0)
  ) {
    throw new Error(
      `${OWNED_PROCESS_GROUP_ERROR}: invalid exact process-group timeout`,
    );
  }
  return retireExactLeaderProcessGroup(exactLeader, {
    timeoutMs: Math.min(
      killGraceMs + termGraceMs,
      timeoutMs ?? Number.POSITIVE_INFINITY,
    ),
  });
}

export async function recoverIdentityOnlyOwnedProcessTree(
  descriptor,
  {
    assertAuthorityCurrent = () => {},
    environment = process.env,
    observeIdentities = observeCurrentUserProcessIdentities,
    platform = process.platform,
    signalGeneration = signalProcessGenerationSync,
    wait = sleep,
  } = {},
) {
  assertAuthorityCurrent();
  // Group-only cleanup leaves seals with the producer. Its final closed census
  // may expire them after it stops; they never authorize detached signals.
  if (descriptor.terminateDetachedOwnedGenerations !== true) return false;
  const view = readOwnershipLedgerSnapshot(descriptor, {
    allowUnhealthyForCleanup: true,
  });
  if (view.identityOnlyProcesses.length === 0) return false;
  if (!view.publicationComplete) {
    throw new Error(
      `${OWNED_PROCESS_GROUP_ERROR}: incomplete identity-only ownership delta`,
    );
  }
  if (platform !== "darwin") {
    throw new Error(
      `${OWNED_PROCESS_GROUP_ERROR}: identity-only ownership recovery is unsupported`,
    );
  }

  const chains = classifyIdentityOnlyProcessChains(
    view.processes,
    view.identityOnlyProcesses,
  );
  const effectiveUid = process.geteuid?.();
  const observeIdentityCensus = ({ timeoutMs }) =>
    observeIdentities({ platform, timeoutMs });
  if (chains.incomplete.length > 0) {
    // A boot-bound generation missing from a closed census cannot return or
    // fork. Its empty current closure is therefore safe to expire even when a
    // later owned generation reused the recorded parent PID.
    const currentUnresolved = identityOwnedRelations(
      chains.incomplete.map(
        (record) => exactOwnedProcessIdentity(record).processIdentity,
      ),
      await observeIdentityCensus({ timeoutMs: STARTUP_HANDSHAKE_WAIT_MS }),
      effectiveUid,
    );
    assertAuthorityCurrent();
    if (currentUnresolved.length > 0) {
      throw new Error(
        `${OWNED_PROCESS_GROUP_ERROR}: identity-only ownership chain is incomplete`,
      );
    }
  }

  await terminateIdentityOwnedTree({
    assertCurrent: assertAuthorityCurrent,
    effectiveUid,
    killGraceMs: gracePeriods(environment).killGraceMs,
    leaderPid: descriptor.leaderPid,
    maxPasses: MAX_FREEZE_PASSES,
    observe: observeIdentityCensus,
    pollIntervalMs: POLL_INTERVAL_MS,
    seedIdentities: [...view.processes, ...chains.complete].map(
      (record) => exactOwnedProcessIdentity(record).processIdentity,
    ),
    signal: signalGeneration,
    timeoutMs: STARTUP_HANDSHAKE_WAIT_MS,
    wait,
  });

  assertAuthorityCurrent();
  writeOwnershipLedger(descriptor, view.processes);
  removeOwnershipLedgerDeltas(descriptor.descriptorPath);
  return true;
}

export async function terminateOwnedDescriptorProcesses(
  descriptor,
  { allowUnhealthyLedger = false } = {},
) {
  if (
    process.env.NODE_ENV === "test" &&
    qaEnvironmentValue(
      process.env,
      "TEST_EXACT_TERMINATION_FAILURE",
    ) === "1"
  ) {
    throw new Error(
      `${OWNED_PROCESS_GROUP_ERROR}: injected exact termination failure`,
    );
  }
  const requested = readFrozenTerminationRequest(descriptor);
  if (requested) {
    // The caller already froze this exact tree. Consume its command input
    // without reopening an unrelated whole-user census in the live owner.
    await terminateFrozenOwnedProcessTree(descriptor, requested, process.env, {
      ownedProcesses: readOwnershipLedger(descriptor, {
        allowUnhealthyForCleanup: allowUnhealthyLedger,
      }),
    });
    return;
  }
  if (await recoverIdentityOnlyOwnedProcessTree(descriptor)) return;
  const readLedger = allowUnhealthyLedger
    ? (currentDescriptor) =>
        readOwnershipLedger(currentDescriptor, {
          allowUnhealthyForCleanup: true,
        })
    : readOwnershipLedger;
  const frozen = await freezeOwnedProcessTree(descriptor, { readLedger });
  await terminateFrozenOwnedProcessTree(descriptor, frozen);
}

export async function stopOwnershipMonitorThenCleanup(
  ownershipMonitor,
  cleanup,
) {
  let monitorFailure;
  try {
    await ownershipMonitor.stop();
  } catch (error) {
    monitorFailure = error;
  }

  try {
    await cleanup(monitorFailure);
  } catch (cleanupFailure) {
    if (monitorFailure) {
      throw new AggregateError(
        [monitorFailure, cleanupFailure],
        `${OWNED_PROCESS_GROUP_ERROR}: ownership monitor and cleanup both failed`,
      );
    }
    throw cleanupFailure;
  }

  if (monitorFailure) throw monitorFailure;
}

export async function stopOwnershipMonitorThenHandoffOnTerminationFailure(
  ownershipMonitor,
  terminate,
  sealedHandoff,
) {
  let monitorFailure;
  try {
    await ownershipMonitor.stop();
  } catch (error) {
    monitorFailure = error;
  }

  try {
    await terminate(monitorFailure);
  } catch (terminationFailure) {
    const cause = monitorFailure
      ? new AggregateError(
          [monitorFailure, terminationFailure],
          `${OWNED_PROCESS_GROUP_ERROR}: ownership monitor and termination both failed`,
        )
      : terminationFailure;
    if (sealedHandoff?.kind === "sealed-cleanup-handoff") {
      return new OwnedProcessCleanupHandoffError(cause);
    }
    throw cause;
  }

  if (monitorFailure) throw monitorFailure;
  return undefined;
}

export function releaseLeadForCleanupHandoff(child) {
  child.channel?.unref?.();
  child.stdio?.[LIVENESS_WITNESS_FD]?.unref?.();
  if (child.connected) child.disconnect();
  child.unref();
}

export async function terminateSealedCleanupHandoff(
  descriptor,
  frozen,
  processController,
  environment = process.env,
  { waitForLeaderExit = true } = {},
) {
  const leader = frozen.processes.find(
    (expected) =>
      expected.pid === descriptor.leaderPid &&
      expected.startMarker === descriptor.leaderStartMarker &&
      expected.kernelStartMarker === descriptor.leaderKernelStartMarker,
  );
  if (!leader) {
    throw new Error(
      `${OWNED_PROCESS_GROUP_ERROR}: sealed cleanup handoff has no exact leader`,
    );
  }
  assertCleanupHandoffProcessAuthority(descriptor, frozen.processes);

  const nonLeaders = exactTerminationOrder(
    frozen.processes,
    descriptor.leaderPid,
  ).filter(({ pid }) => pid !== descriptor.leaderPid);
  const liveNonLeaders = [];
  for (const expected of nonLeaders) {
    const state = processController.generationState(expected);
    if (state === "gone") continue;
    if (state !== "quiescent") {
      throw new Error(
        `${OWNED_PROCESS_GROUP_ERROR}: sealed cleanup generation is no longer quiescent`,
      );
    }
    liveNonLeaders.push(expected);
  }

  // The sampler's barrier sealed every captured descendant while stopped.
  // Keep the exact lead runnable only as the cleanup anchor so Linux can reap
  // adopted descendants. The sealed lead can only await this successor. The
  // successor consumes the immutable nonleader set before retiring a live lead.
  let leaderState = processController.generationState(leader);
  if (
    leaderState !== "gone" &&
    leaderState !== "running" &&
    leaderState !== "quiescent"
  ) {
    throw new Error(
      `${OWNED_PROCESS_GROUP_ERROR}: sealed cleanup lead state is unavailable`,
    );
  }
  if (leaderState === "quiescent") {
    if (!processController.signalGeneration(leader, "SIGCONT")) {
      leaderState = processController.generationState(leader);
      if (leaderState !== "gone") {
        throw new Error(
          `${OWNED_PROCESS_GROUP_ERROR}: sealed cleanup handoff lost its exact lead`,
        );
      }
    } else {
      leaderState = await waitForExactKernelGenerationRunning(
        leader,
        gracePeriods(environment).termGraceMs,
        processController,
      );
      if (leaderState !== "running" && leaderState !== "gone") {
        throw new Error(
          `${OWNED_PROCESS_GROUP_ERROR}: sealed cleanup lead did not resume`,
        );
      }
    }
  }
  for (const expected of liveNonLeaders) {
    processController.signalGeneration(expected, "SIGKILL");
  }
  const surviving = await waitForExactKernelGenerationsExit(
    liveNonLeaders,
    gracePeriods(environment).killGraceMs,
    processController,
  );
  if (surviving.length > 0) {
    throw new Error(
      `${OWNED_PROCESS_GROUP_ERROR}: sealed cleanup generations survived SIGKILL: ` +
        surviving.map(({ pid }) => pid).join(","),
    );
  }
  if (
    environment.NODE_ENV === "test" &&
    qaEnvironmentValue(
      environment,
      "TEST_CLEANUP_HANDOFF_SUCCESSOR_PRE_LEADER_FAILURE",
    ) === "1"
  ) {
    throw new Error(
      `${OWNED_PROCESS_GROUP_ERROR}: injected cleanup successor failure before lead retirement`,
    );
  }
  // Signal a surviving lead only after every other exact generation is gone.
  // The supervisor combines its inherited witness with a final read-only check
  // of this sealed snapshot before invoking its caller-owned completion action.
  if (leaderState === "gone") return;
  processController.signalGeneration(leader, "SIGKILL");
  if (!waitForLeaderExit) return;
  const liveLeader = await waitForExactKernelGenerationsExit(
    [leader],
    gracePeriods(environment).killGraceMs,
    processController,
  );
  if (liveLeader.length > 0) {
    throw new Error(
      `${OWNED_PROCESS_GROUP_ERROR}: sealed cleanup leader survived SIGKILL`,
    );
  }
}

export async function terminateAfterOwnerExit(
  descriptorPath,
  expectedSupervisorPid,
  launchOwner,
) {
  const descriptor = readOwnedProcessGroup(
    descriptorPath,
    expectedSupervisorPid,
  );
  const snapshot = cleanupHandoffSnapshotPath(descriptor.descriptorPath);
  let frozen;
  let missingSnapshotCause;
  try {
    frozen = readFrozenProcessTree(snapshot, descriptor);
  } catch (cause) {
    if (
      cause?.code !== "ENOENT" ||
      descriptor.terminateDetachedOwnedGenerations === true
    ) {
      throw new Error(
        `${OWNED_PROCESS_GROUP_ERROR}: exact successor cleanup requires a valid sealed snapshot`,
        { cause },
      );
    }
    missingSnapshotCause = cause;
  }
  const processController = exactProcessControllerForDescriptor(
    descriptor.descriptorPath,
  );
  if (
    exactGenerationIsLive(
      launchOwner,
      processController,
    )
  ) {
    throw new Error(
      `${OWNED_PROCESS_GROUP_ERROR}: launch owner is still live before successor cleanup`,
    );
  }
  const expectedSupervisor = {
    kernelStartMarker: descriptor.supervisorKernelStartMarker,
    pid: descriptor.supervisorPid,
    startMarker: descriptor.supervisorStartMarker,
  };
  const supervisorIsLive = exactGenerationIsLive(
    expectedSupervisor,
    processController,
  );
  if (!frozen) {
    if (supervisorIsLive) {
      throw new Error(
        `${OWNED_PROCESS_GROUP_ERROR}: exact successor cleanup requires a valid sealed snapshot`,
        { cause: missingSnapshotCause },
      );
    }
    const expectedLeader = {
      kernelStartMarker: descriptor.leaderKernelStartMarker,
      pid: descriptor.leaderPid,
      startMarker: descriptor.leaderStartMarker,
    };
    if (
      !exactGenerationIsLive(
        expectedLeader,
        processController,
      )
    ) {
      throw new Error(
        `${OWNED_PROCESS_GROUP_ERROR}: hard-crash cleanup lost its exact group leader`,
      );
    }
    frozen = await freezeOwnedProcessTree(descriptor, {
      includeDetachedOwnedGenerations: false,
      processController,
      publishFrozen: (value) => writeAtomicJson(snapshot, value),
    });
  }
  await terminateSealedCleanupHandoff(
    descriptor,
    frozen,
    processController,
    process.env,
    { waitForLeaderExit: !supervisorIsLive },
  );
}

export async function waitForSupervisorExit(
  descriptor,
  timeoutMs = DEFAULT_TERM_GRACE_MS + DEFAULT_KILL_GRACE_MS,
) {
  if (!descriptor.supervisorKernelStartMarker) {
    throw new Error(
      `${OWNED_PROCESS_GROUP_ERROR}: descriptor has no supervisor generation`,
    );
  }
  const expectedSupervisor = {
    kernelStartMarker: descriptor.supervisorKernelStartMarker,
    pid: descriptor.supervisorPid,
  };
  const live = await waitForExactProcessExit(
    [expectedSupervisor],
    timeoutMs,
  );
  if (live.length > 0) {
    throw new Error(
      `${OWNED_PROCESS_GROUP_ERROR}: exact supervisor did not exit`,
    );
  }
}

export async function waitForSupervisorAndComplete(descriptor) {
  await waitForSupervisorExit(descriptor);
  removeOwnedDescriptor(descriptor.descriptorPath, descriptor);
}
