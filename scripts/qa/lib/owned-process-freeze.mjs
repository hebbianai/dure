import path from "node:path";
import {
  observeProcessMembers,
  processMemberSnapshots,
} from "../../lib/process-identity.mjs";
import { ownedProcessGenerationDigestV1 } from "./owned-process-persistence-v1.mjs";
import {
  HARD_CONTAINMENT_KINDS,
  HARD_PROCESS_CONTAINMENT_CAPABILITY,
  MAX_FREEZE_PASSES,
  OWNED_PROCESS_EXIT_RECEIPT_SCHEMA,
  OWNED_PROCESS_GROUP_ERROR,
  POLL_INTERVAL_MS,
  PROCESS_IDENTITY_WAIT_MS,
  STARTUP_HANDSHAKE_WAIT_MS,
  assertSafeGroup,
  boundedDiagnostic,
  canonicalPids,
  classifiedOwnedGeneration,
  classifyOwnedProcess,
  directoryIdentity,
  exactGenerationIsLive,
  exactProcessControllerForDescriptor,
  fileIdentity,
  gracePeriods,
  kernelStartMarker,
  ledgerProducerExitGraceMs,
  observationMembers,
  observationTimeout,
  observeProcessClosureCandidates,
  ownedProcessClosure,
  ownedProcessFromMember,
  parsedKernelStartMarker,
  positiveInteger,
  processIsStopped,
  sameOwnedMetadata,
  samePersistedGeneration,
  signalExactProcess,
  sleep,
} from "./owned-process-kernel-identity.mjs";
import {
  frozenProcessSnapshot,
  ownershipLedgerPath,
  readOwnershipLedger,
} from "./owned-process-ledger.mjs";

export async function freezeOwnedProcessTree(
  descriptor,
  {
    includeDetachedOwnedGenerations = true,
    observeMembers = observeProcessMembers,
    processController: injectedProcessController,
    publishFrozen = () => {},
    readLedger = readOwnershipLedger,
    signalExact = signalExactProcess,
    wait = sleep,
  } = {},
) {
  if (
    !descriptor.leaderKernelStartMarker ||
    !descriptor.leaderStartMarker ||
    !descriptor.supervisorStartMarker
  ) {
    throw new Error(
      `${OWNED_PROCESS_GROUP_ERROR}: descriptor has incomplete process generations`,
    );
  }
  assertSafeGroup(descriptor.groupId);
  const processController =
    injectedProcessController ??
    exactProcessControllerForDescriptor(descriptor.descriptorPath);
  const deadline = performance.now() + STARTUP_HANDSHAKE_WAIT_MS;
  const allowsDetachedExactSignals =
    includeDetachedOwnedGenerations &&
    descriptor.terminateDetachedOwnedGenerations === true;
  const stoppedByCleanup = new Map();
  const observePoints = async (pids, label) => {
    const requestedPids = canonicalPids(pids);
    return observationMembers(
      await observeMembers(
        { kind: "point", pids: requestedPids },
        observationTimeout(deadline),
      ),
      { kind: "point", requestedPids },
      label,
    );
  };
  const stopOwnedGeneration = (expected, observed) => {
    if (
      observed &&
      observed.groupId !== descriptor.groupId &&
      !allowsDetachedExactSignals
    ) {
      throw new Error(
        `${OWNED_PROCESS_GROUP_ERROR}: owned group changed before exact signal`,
      );
    }
    if (!observed || processIsStopped(observed)) return false;
    const stopped = signalExact(expected, "SIGSTOP", {
      member: observed,
      signalGeneration: processController.signalGeneration,
    });
    if (stopped) stoppedByCleanup.set(expected.pid, expected);
    return stopped;
  };
  const expectedLeader = {
    kernelStartMarker: descriptor.leaderKernelStartMarker,
    pid: descriptor.leaderPid,
    startMarker: descriptor.leaderStartMarker,
  };
  const rollbackFreeze = () => {
    const failures = [];
    const ordered = exactTerminationOrder(
      stoppedByCleanup.values(),
      descriptor.leaderPid,
    );
    for (const expected of ordered) {
      try {
        processController.signalGeneration(expected, "SIGCONT");
      } catch (error) {
        failures.push({ error, identity: String(expected.pid) });
      }
    }
    return failures;
  };

  try {
    const historical = readLedger(descriptor);
    const captured = new Map(
      historical.map((record) => [record.pid, record]),
    );
    const initial = await observeProcessClosureCandidates(
      descriptor,
      captured.values(),
      observeMembers,
      deadline,
    );
    let leaderState = classifyOwnedProcess(
      expectedLeader,
      initial,
      "the process group leader",
    );
    let leader = leaderState.member;
    const requiresLeaderAnchor = Boolean(leader);
    if (leaderState.kind === "reused") {
      throw new Error(
        `${OWNED_PROCESS_GROUP_ERROR}: process group leader generation changed`,
      );
    }
    if (leader) {
      if (leader.groupId !== descriptor.groupId) {
        throw new Error(
          `${OWNED_PROCESS_GROUP_ERROR}: exact leader no longer anchors its process group`,
        );
      }
      stopOwnedGeneration(expectedLeader, leader);
      const leaderStopDeadline = Date.now() + PROCESS_IDENTITY_WAIT_MS;
      while (
        leader &&
        !processIsStopped(leader) &&
        Date.now() < leaderStopDeadline
      ) {
        await wait(POLL_INTERVAL_MS);
        const point = await observePoints(
          [expectedLeader.pid],
          "process group leader stop observation",
        );
        leaderState = classifyOwnedProcess(
          expectedLeader,
          point,
          "the process group leader",
        );
        leader = leaderState.member;
        if (leaderState.kind === "reused") {
          throw new Error(
            `${OWNED_PROCESS_GROUP_ERROR}: process group leader generation changed while stopping`,
          );
        }
      }
      if (leader && !processIsStopped(leader)) {
        throw new Error(
          `${OWNED_PROCESS_GROUP_ERROR}: process group leader did not stop`,
        );
      }
      if (!leader) {
        throw new Error(
          `${OWNED_PROCESS_GROUP_ERROR}: process group lost its exact leader anchor`,
        );
      }
      if (leader) {
        if (leader.groupId !== descriptor.groupId) {
          throw new Error(
            `${OWNED_PROCESS_GROUP_ERROR}: exact leader escaped its group while stopping`,
          );
        }
      }
    }

    let lastOwned = [];
    let lastLedgerUncaptured = [];
    for (let pass = 0; pass < MAX_FREEZE_PASSES; pass += 1) {
      let discovered = false;
      for (const record of readLedger(descriptor)) {
        const previous = captured.get(record.pid);
        if (previous && !samePersistedGeneration(previous, record)) {
          throw new Error(
            `${OWNED_PROCESS_GROUP_ERROR}: ownership ledger reused a process id`,
          );
        }
        if (!previous) {
          captured.set(record.pid, record);
          discovered ||= allowsDetachedExactSignals ||
            record.groupId === descriptor.groupId;
        }
      }
      const candidates = await observeProcessClosureCandidates(
        descriptor,
        captured.values(),
        observeMembers,
        deadline,
      );
      const exactLeaderState = classifyOwnedProcess(
        expectedLeader,
        candidates,
        "the process group leader",
      );
      const exactLeader = exactLeaderState.member;
      if (exactLeaderState.kind === "reused") {
        throw new Error(
          `${OWNED_PROCESS_GROUP_ERROR}: process group leader generation changed during freeze`,
        );
      }
      if (requiresLeaderAnchor && !exactLeader) {
        throw new Error(
          `${OWNED_PROCESS_GROUP_ERROR}: process group lost its exact leader anchor`,
        );
      }
      const owned = ownedProcessClosure(
        descriptor.groupId,
        candidates,
        captured.values(),
        { seedProcessGroup: Boolean(exactLeader) },
      );
      for (const member of owned) {
        const previous = captured.get(member.pid);
        if (
          previous &&
          classifyOwnedProcess(
            previous,
            [member],
            "an owned process generation",
          ).kind !== "current"
        ) {
          throw new Error(
            `${OWNED_PROCESS_GROUP_ERROR}: owned process generation changed during freeze`,
          );
        }
        const ownedGeneration = ownedProcessFromMember(member, previous);
        if (!previous || !sameOwnedMetadata(previous, ownedGeneration)) {
          captured.set(member.pid, ownedGeneration);
          discovered ||= allowsDetachedExactSignals ||
            member.groupId === descriptor.groupId;
        }
        if (
          (member.groupId === descriptor.groupId ||
            allowsDetachedExactSignals) &&
          !processIsStopped(member)
        ) {
          stopOwnedGeneration(ownedGeneration, member);
        }
      }
      await wait(POLL_INTERVAL_MS);
      const settledCandidates = await observeProcessClosureCandidates(
        descriptor,
        captured.values(),
        observeMembers,
        deadline,
      );
      const settledLeaderState = classifyOwnedProcess(
        expectedLeader,
        settledCandidates,
        "the process group leader",
      );
      const settledLeader = settledLeaderState.member;
      if (settledLeaderState.kind === "reused") {
        throw new Error(
          `${OWNED_PROCESS_GROUP_ERROR}: process group leader generation changed after freeze`,
        );
      }
      if (requiresLeaderAnchor && !settledLeader) {
        throw new Error(
          `${OWNED_PROCESS_GROUP_ERROR}: process group lost its exact leader anchor`,
        );
      }
      const settled = ownedProcessClosure(
        descriptor.groupId,
        settledCandidates,
        captured.values(),
        { seedProcessGroup: Boolean(settledLeader) },
      );
      for (const [pid, expected] of stoppedByCleanup) {
        const observed = classifyOwnedProcess(
          expected,
          settled,
          "a stopped owned process",
        ).member;
        if (!observed) {
          stoppedByCleanup.delete(pid);
          continue;
        }
        if (
          observed.groupId !== descriptor.groupId &&
          !allowsDetachedExactSignals
        ) {
          throw new Error(
            `${OWNED_PROCESS_GROUP_ERROR}: exact process escaped its group while stopping`,
          );
        }
      }
      const currentContained = allowsDetachedExactSignals
        ? settled
        : settled.filter(({ groupId }) => groupId === descriptor.groupId);
      lastOwned = currentContained;
      const allStopped = currentContained.every(processIsStopped);
      const hasUncaptured = currentContained.some((member) => {
        const previous = captured.get(member.pid);
        return !previous ||
          classifyOwnedProcess(
            previous,
            [member],
            "a captured owned process",
          ).kind !== "current";
      });
      const latestLedger = readLedger(descriptor);
      const ledgerUncaptured = latestLedger.filter((record) => {
        if (
          !allowsDetachedExactSignals &&
          record.groupId !== descriptor.groupId
        ) {
          return false;
        }
        return !samePersistedGeneration(captured.get(record.pid), record);
      });
      lastLedgerUncaptured = ledgerUncaptured;
      if (
        !discovered &&
        !hasUncaptured &&
        ledgerUncaptured.length === 0 &&
        allStopped
      ) {
        const frozen = frozenProcessSnapshot(
          descriptor,
          [...captured.values()].filter(
            (record) =>
              allowsDetachedExactSignals ||
              record.groupId === descriptor.groupId,
          ),
        );
        // Snapshot publication is the commit point for a frozen tree. Keep it
        // inside this transaction so a write/rename failure resumes only the
        // exact generations this invocation stopped before returning an error.
        publishFrozen(frozen);
        return frozen;
      }
    }
    throw new Error(
      `${OWNED_PROCESS_GROUP_ERROR}: owned process tree did not quiesce ` +
        `(owned=${lastOwned.map(({ pid, state }) => `${pid}:${state}`).join(",")}; ` +
        `ledger=${lastLedgerUncaptured.map(({ pid }) => pid).join(",")})`,
    );
  } catch (error) {
    const rollbackFailures = rollbackFreeze();
    if (rollbackFailures.length > 0) {
      throw new AggregateError(
        [
          error,
          ...rollbackFailures.map((failure) => failure.error),
        ],
        `${OWNED_PROCESS_GROUP_ERROR}: freeze rollback failed for exact processes: ` +
          rollbackFailures
            .map((failure) => failure.identity)
            .join(",") +
          `; original=${boundedDiagnostic(
            error instanceof Error ? error.message : error,
          )}`,
      );
    }
    throw error;
  }
}

function liveExactProcesses(expected) {
  const observation = processMemberSnapshots(
    expected.map(({ pid }) => pid),
  );
  if (observation.status !== "complete") {
    throw new Error(
      `${OWNED_PROCESS_GROUP_ERROR}: exact process exit observation is incomplete: ${observation.reason}`,
    );
  }
  const observedByPid = new Map(
    observation.members.map((member) => [member.pid, member]),
  );
  return expected
    .filter(({ pid, generation }) => classifiedOwnedGeneration(
      generation,
      observedByPid.get(pid),
      "cleanup liveness",
    ).kind === "current")
    .map(({ process }) => process);
}

export function exactTerminationOrder(processes, leaderPid) {
  return [...processes].sort((left, right) => {
    const leaderOrder =
      Number(left.pid === leaderPid) - Number(right.pid === leaderPid);
    return leaderOrder || left.pid - right.pid;
  });
}

export async function waitForExactProcessExit(
  processes,
  timeoutMs,
) {
  const expected = processes.map((process) => ({
    pid: positiveInteger(process?.pid, "owned process identity pid"),
    generation: parsedKernelStartMarker(
      process.kernelStartMarker, "owned process kernel start marker",
    ),
    process,
  }));
  // One saturated native observation can consume the entire grace period.
  // Require a small evidence floor so one pre-exit sighting is not terminal;
  // this may extend the wait but never weakens exact-generation matching.
  const MIN_EXIT_OBSERVATIONS = 3;
  const deadline = Date.now() + timeoutMs;
  let observations = 1;
  let live = liveExactProcesses(expected);
  while (
    live.length > 0 &&
    (Date.now() < deadline || observations < MIN_EXIT_OBSERVATIONS)
  ) {
    await sleep(POLL_INTERVAL_MS);
    live = liveExactProcesses(expected);
    observations += 1;
  }
  return live;
}

async function waitForExactKernelGenerations(processes, timeoutMs, isPending) {
  const deadline = Date.now() + timeoutMs;
  let pending = processes.filter(isPending);
  while (pending.length > 0 && Date.now() < deadline) {
    await sleep(POLL_INTERVAL_MS);
    pending = pending.filter(isPending);
  }
  return pending;
}

export async function waitForExactKernelGenerationsExit(
  processes,
  timeoutMs,
  processController,
) {
  return waitForExactKernelGenerations(processes, timeoutMs, (expected) =>
    exactGenerationIsLive(
      expected,
      processController,
    ),
  );
}

export async function verifySealedCleanupHandoffExited(
  frozen,
  processController,
  timeoutMs,
) {
  const surviving = await waitForExactKernelGenerationsExit(
    frozen.processes,
    timeoutMs,
    processController,
  );
  if (surviving.length > 0) {
    throw new Error(
      `${OWNED_PROCESS_GROUP_ERROR}: sealed cleanup generations remain live: ` +
        surviving.map(({ pid }) => pid).join(","),
    );
  }
}

export async function waitForExactKernelGenerationsStopped(
  processes,
  timeoutMs,
  processController,
) {
  return waitForExactKernelGenerations(
    processes,
    timeoutMs,
    (expected) => processController.generationState(expected) === "running",
  );
}

export async function waitForExactKernelGenerationRunning(
  expected,
  timeoutMs,
  processController,
) {
  const deadline = Date.now() + timeoutMs;
  let state = processController.generationState(expected);
  while (state === "quiescent" && Date.now() < deadline) {
    await sleep(POLL_INTERVAL_MS);
    state = processController.generationState(expected);
  }
  return state;
}

export async function verifyOwnedProcessTreeExited(
  descriptor,
  environment = process.env,
  {
    readLedger = readOwnershipLedger,
    sleepForLedgerStability = sleep,
    waitForExit = waitForExactProcessExit,
  } = {},
) {
  const { killGraceMs, termGraceMs } = gracePeriods(environment);
  const waitMs = termGraceMs + killGraceMs;
  // TERM/KILL grace bounds the processes we signal. The supervisor is the
  // independent ledger producer: after the frozen tree exits it can still be
  // draining observer frames and publishing the final ledger on a saturated
  // self-hosted runner. Keep observing only its exact kernel generation for a
  // longer bounded interval. This cannot adopt a reused PID or authorize an
  // uncertain root retirement; exhausting the bound still fails closed.
  const producerWaitMs = Math.max(
    waitMs,
    ledgerProducerExitGraceMs(environment),
  );
  const liveSupervisor = await waitForExit(
    [
      {
        kernelStartMarker: descriptor.supervisorKernelStartMarker,
        pid: descriptor.supervisorPid,
      },
    ],
    producerWaitMs,
  );
  if (liveSupervisor.length > 0) {
    throw new Error(
      `${OWNED_PROCESS_GROUP_ERROR}: ownership ledger producer is still live after exact-generation wait ` +
        `(pid=${liveSupervisor[0].pid}; timeoutMs=${producerWaitMs})`,
    );
  }
  const historical = readLedger(descriptor);
  await sleepForLedgerStability(POLL_INTERVAL_MS);
  const confirmed = readLedger(descriptor);
  if (JSON.stringify(historical) !== JSON.stringify(confirmed)) {
    throw new Error(
      `${OWNED_PROCESS_GROUP_ERROR}: ownership ledger changed after its producer exited`,
    );
  }
  if (confirmed.length > 0) {
    const surviving = await waitForExit(
      confirmed,
      waitMs,
    );
    if (surviving.length > 0) {
      throw new Error(
        `${OWNED_PROCESS_GROUP_ERROR}: exact owned process generations remain outside the frozen group: ` +
          surviving.map(({ pid }) => pid).join(","),
      );
    }
  }
  return ownedProcessExitReceipt(
    descriptor,
    confirmed,
  );
}

function receiptProcessIdentity(pid, startMarker, kernelStartMarker) {
  return { kernelStartMarker, pid, startMarker };
}

function ownedProcessExitReceipt(
  descriptor,
  confirmed,
) {
  const descriptorPath = path.resolve(descriptor.descriptorPath);
  const stateRoot = path.dirname(descriptorPath);
  const hardContainmentKind =
    descriptor.terminateDetachedOwnedGenerations === true &&
    descriptor.hardContainmentKind ===
      HARD_CONTAINMENT_KINDS.get(process.platform)
      ? descriptor.hardContainmentKind
      : undefined;
  return {
    capability: hardContainmentKind
      ? HARD_PROCESS_CONTAINMENT_CAPABILITY
      : "exact_process_observation_v1",
    descriptor: {
      groupId: descriptor.groupId,
      identity: fileIdentity(descriptorPath, "process descriptor"),
      leader: receiptProcessIdentity(
        descriptor.leaderPid,
        descriptor.leaderStartMarker,
        descriptor.leaderKernelStartMarker,
      ),
      name: path.basename(descriptorPath),
      supervisor: receiptProcessIdentity(
        descriptor.supervisorPid,
        descriptor.supervisorStartMarker,
        descriptor.supervisorKernelStartMarker,
      ),
    },
    ownedGenerations: {
      count: confirmed.length,
      digest: ownedProcessGenerationDigestV1(confirmed),
      ledgerIdentity: fileIdentity(
        ownershipLedgerPath(descriptorPath),
        "ownership ledger",
      ),
    },
    ...(hardContainmentKind
      ? {
          hardContainment: {
            generationAtomicSignals: true,
            kind: hardContainmentKind,
          },
        }
      : {}),
    platform: process.platform,
    schema: OWNED_PROCESS_EXIT_RECEIPT_SCHEMA,
    stateRootIdentity: directoryIdentity(stateRoot, "process state root"),
  };
}
