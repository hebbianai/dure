import fs from "node:fs";
import path from "node:path";
import {
  observeCurrentUserProcessIdentities,
  observeProcessMembers,
} from "../../lib/process-identity.mjs";
import { startMacosOwnershipObserver as startMacosOwnershipObserverProcess } from "./macos-ownership-observer.mjs";
import { identityOwnedRelations } from "./owned-process-identity-recovery.mjs";
import { ownedProcessGenerationDigestV1 } from "./owned-process-persistence-v1.mjs";
import { qaEnvironmentValue } from "./qa-environment.mjs";
import {
  HARD_CONTAINMENT_KINDS,
  MAX_FREEZE_PASSES,
  OWNED_PROCESS_GENERATION_LIMIT,
  OWNED_PROCESS_GROUP_ERROR,
  POLL_INTERVAL_MS,
  PROCESS_IDENTITY_WAIT_MS,
  STARTUP_HANDSHAKE_WAIT_MS,
  boundedMilliseconds,
  classifyOwnedProcess,
  exactOwnedProcessIdentity,
  exactProcessControllerForDescriptor,
  gracePeriods,
  kernelStartMarker,
  observeProcessClosureCandidates,
  ownedProcessClosure,
  ownedProcessFromMember,
  sameOwnedMetadata,
  sleep,
} from "./owned-process-kernel-identity.mjs";
import {
  frozenProcessSnapshot,
  ledgerIdentityOnlyProcess,
  ledgerProcess,
  removeOwnershipLedgerDeltas,
  writeOwnershipIdentityDelta,
  writeOwnershipLedger,
  writeOwnershipLedgerDelta,
} from "./owned-process-ledger.mjs";
import {
  exactTerminationOrder,
  waitForExactKernelGenerationsStopped,
} from "./owned-process-freeze.mjs";
import { cleanupHandoffProcesses } from "./owned-process-termination.mjs";

export async function startOwnershipLedgerSampler(
  descriptor,
  initialProcesses,
  continuousOwnershipSampling,
  {
    observeIdentities = observeCurrentUserProcessIdentities,
    observeMembers = observeProcessMembers,
    processController: injectedProcessController,
    startNativeObserver =
      process.platform === "darwin"
        ? startMacosOwnershipObserverProcess
        : undefined,
  } = {},
) {
  const processController =
    injectedProcessController ??
    exactProcessControllerForDescriptor(descriptor.descriptorPath);
  const known = new Map(
    initialProcesses.map((record) => [record.pid, ledgerProcess(record)]),
  );
  const identityOnly = new Map();
  let failure;
  let reportTerminalFailure;
  const terminalFailure = new Promise((resolve) => {
    reportTerminalFailure = resolve;
  });
  let stopped = false;
  let sealed = false;
  let nativeObserver;
  let injectedRuntimeFailureTimer;
  let ledgerDeltaSequence = 0;

  const checkpointLedger = (healthy = true, failureReason) => {
    writeOwnershipLedger(
      descriptor,
      known.values(),
      healthy,
      failureReason,
      identityOnly.values(),
    );
    removeOwnershipLedgerDeltas(descriptor.descriptorPath);
    ledgerDeltaSequence = 0;
  };

  const expireStoppedIdentityOnlyProcesses = async () => {
    if (
      process.platform !== "darwin" ||
      descriptor.terminateDetachedOwnedGenerations === true ||
      identityOnly.size === 0
    ) {
      return;
    }
    const current = identityOwnedRelations(
      [...identityOnly.values()].map(
        (record) => exactOwnedProcessIdentity(record).processIdentity,
      ),
      await observeIdentities({
        platform: process.platform,
        timeoutMs: STARTUP_HANDSHAKE_WAIT_MS,
      }),
      process.geteuid?.(),
    );
    if (current.length === 0) identityOnly.clear();
  };

  const markUnhealthy = (error) => {
    if (sealed || stopped) return;
    if (!failure) {
      failure = error;
      reportTerminalFailure(error);
    }
    try {
      const failureReason = String(
        error instanceof Error ? error.message : error,
      ).slice(0, 512);
      checkpointLedger(false, failureReason);
    } catch {
      // The original sampling failure remains the authoritative reason that
      // cleanup cannot claim exact ownership.
    }
  };

  let sampleInFlight;
  const sample = () => {
    if (sampleInFlight) return sampleInFlight;
    sampleInFlight = (async () => {
      if (failure || stopped || sealed) return;
      try {
        const historical = [...known.values()];
        const candidates = await observeProcessClosureCandidates(
          descriptor,
          historical,
          observeMembers,
          performance.now() + STARTUP_HANDSHAKE_WAIT_MS,
        );
        if (failure || stopped || sealed) return;
        const expectedLeader = {
          kernelStartMarker: descriptor.leaderKernelStartMarker,
          pid: descriptor.leaderPid,
          startMarker: descriptor.leaderStartMarker,
        };
        const leaderState = classifyOwnedProcess(
          expectedLeader,
          candidates,
          "ownership sampling",
        );
        if (leaderState.kind === "reused") {
          throw new Error(
            `${OWNED_PROCESS_GROUP_ERROR}: process group leader generation changed while sampling`,
          );
        }
        const owned = ownedProcessClosure(
          descriptor.groupId,
          candidates,
          historical,
          { seedProcessGroup: leaderState.kind === "current" },
        );
        let changed = false;
        for (const member of owned) {
          const previous = known.get(member.pid);
          const sameGeneration = previous && classifyOwnedProcess(
            previous,
            [member],
            "ownership sampling",
          ).kind === "current";
          const observed = ownedProcessFromMember(
            member,
            sameGeneration ? previous : undefined,
          );
          if (!sameOwnedMetadata(previous, observed)) {
            known.set(member.pid, ledgerProcess(observed));
            identityOnly.delete(member.pid);
            changed = true;
            if (
              known.size + identityOnly.size >
                OWNED_PROCESS_GENERATION_LIMIT
            ) {
              throw new Error(
                `${OWNED_PROCESS_GROUP_ERROR}: ownership ledger limit exceeded`,
              );
            }
          }
        }
        if (changed) checkpointLedger();
      } catch (error) {
        markUnhealthy(error);
      }
    })().finally(() => {
      sampleInFlight = undefined;
    });
    return sampleInFlight;
  };

  const admit = (record) => {
    if (failure || stopped || sealed) return;
    const previous = known.get(record.pid);
    if (
      previous &&
      previous.startMarker === record.startMarker &&
      previous.kernelStartMarker === record.kernelStartMarker &&
      previous.parentPid === record.parentPid &&
      previous.groupId === record.groupId &&
      previous.sessionId === record.sessionId
    ) {
      return;
    }
    known.set(record.pid, ledgerProcess(record));
    identityOnly.delete(record.pid);
    if (known.size + identityOnly.size > OWNED_PROCESS_GENERATION_LIMIT) {
      markUnhealthy(
        new Error(`${OWNED_PROCESS_GROUP_ERROR}: ownership ledger limit exceeded`),
      );
      return;
    }
    ledgerDeltaSequence += 1;
    writeOwnershipLedgerDelta(descriptor, record, ledgerDeltaSequence);
  };

  const admitIdentity = (record) => {
    if (failure || stopped || sealed) return;
    const validated = ledgerIdentityOnlyProcess(record);
    const full = known.get(validated.pid);
    if (full?.kernelStartMarker === validated.kernelStartMarker) return;
    const previous = identityOnly.get(validated.pid);
    if (
      previous?.kernelStartMarker === validated.kernelStartMarker &&
      previous.parentPid === validated.parentPid &&
      previous.parentKernelStartMarker === validated.parentKernelStartMarker
    ) {
      return;
    }
    known.delete(validated.pid);
    identityOnly.set(validated.pid, validated);
    if (known.size + identityOnly.size > OWNED_PROCESS_GENERATION_LIMIT) {
      markUnhealthy(
        new Error(`${OWNED_PROCESS_GROUP_ERROR}: ownership ledger limit exceeded`),
      );
      return;
    }
    ledgerDeltaSequence += 1;
    writeOwnershipIdentityDelta(
      descriptor,
      validated,
      ledgerDeltaSequence,
    );
  };

  checkpointLedger();
  await sample();
  if (failure) throw failure;
  let timer;
  const scheduleNextSample = () => {
    timer = setTimeout(() => {
      void sample().then(() => {
        if (!failure && !stopped && !sealed) scheduleNextSample();
      });
    }, POLL_INTERVAL_MS);
  };
  if (continuousOwnershipSampling && startNativeObserver) {
    nativeObserver = startNativeObserver(
      descriptor,
      known,
      { admit, fail: markUnhealthy, seal: admitIdentity },
    );
    try {
      await nativeObserver.ready();
    } catch (error) {
      markUnhealthy(error);
      throw error;
    }
    if (
      process.env.NODE_ENV === "test" &&
      qaEnvironmentValue(
        process.env,
        "TEST_OWNERSHIP_MONITOR_RUNTIME_FAILURE",
      ) === "1" &&
      qaEnvironmentValue(
        process.env,
        "TEST_REQUEST_TERMINATION_BEFORE_MONITOR_FAILURE",
      ) !== "1"
    ) {
      injectedRuntimeFailureTimer = setTimeout(
        () => {
          markUnhealthy(
            new Error(
              `${OWNED_PROCESS_GROUP_ERROR}: injected ownership monitor runtime failure`,
            ),
          );
        },
        50,
      );
    }
  } else if (continuousOwnershipSampling) {
    scheduleNextSample();
  }
  return {
    terminalFailure,
    async admitCommandGate(expected) {
      if (nativeObserver) await nativeObserver.barrier();
      else {
        // An in-flight census may predate the command's startup handshake.
        // Finish it, then observe again before deciding command ownership.
        if (sampleInFlight) await sampleInFlight;
        await sample();
      }
      if (failure) throw failure;
      const observed = known.get(expected.pid);
      const leader = known.get(descriptor.leaderPid);
      if (
        !observed ||
        !leader ||
        observed.groupId !== descriptor.groupId ||
        observed.parentPid !== descriptor.leaderPid
      ) {
        throw new Error(
          `${OWNED_PROCESS_GROUP_ERROR}: command gate was not admitted by the ownership observer`,
        );
      }
      if (process.env.NODE_ENV === "test") {
        const admissionDelayMs = boundedMilliseconds(
          qaEnvironmentValue(
            process.env,
            "TEST_COMMAND_GATE_ADMISSION_DELAY_MS",
          ),
          0,
          "DURE_QA_TEST_COMMAND_GATE_ADMISSION_DELAY_MS",
        );
        if (admissionDelayMs > 0) {
          fs.writeFileSync(
            `${descriptor.descriptorPath}.command-gate-admission`,
            `${expected.pid}\n`,
            { flag: "wx", mode: 0o600 },
          );
          await sleep(admissionDelayMs);
        }
      }
      return observed;
    },
    assertHealthy() {
      if (failure) throw failure;
    },
    invalidate(error) {
      markUnhealthy(error);
    },
    async sealCleanupHandoff(publishFrozen) {
      if (stopped) {
        throw new Error(
          `${OWNED_PROCESS_GROUP_ERROR}: ownership monitor is already stopped`,
        );
      }
      if (failure) throw failure;
      if (
        process.platform === "linux" &&
        descriptor.terminateDetachedOwnedGenerations === true &&
        descriptor.hardContainmentKind !==
          HARD_CONTAINMENT_KINDS.get("linux")
      ) {
        throw new Error(
          `${OWNED_PROCESS_GROUP_ERROR}: Linux cleanup handoff requires subreaper containment`,
        );
      }
      const settleIdentityOnly = async () => {
        const deadline = Date.now() + PROCESS_IDENTITY_WAIT_MS;
        while (true) {
          if (nativeObserver) await nativeObserver.barrier();
          else await sample();
          if (failure) throw failure;
          for (const expected of identityOnly.values()) {
            if (processController.generationState(expected) === "gone") {
              identityOnly.delete(expected.pid);
            }
          }
          if (identityOnly.size === 0) return;
          if (Date.now() >= deadline) {
            throw new Error(
              `${OWNED_PROCESS_GROUP_ERROR}: live identity-only ownership remained unresolved while sealing cleanup handoff`,
            );
          }
          await sleep(POLL_INTERVAL_MS);
        }
      };
      const stoppedBySeal = new Map();
      try {
        for (let pass = 0; pass < MAX_FREEZE_PASSES; pass += 1) {
          await settleIdentityOnly();
          const before = cleanupHandoffProcesses(
            descriptor,
            known.values(),
            processController,
          );
          if (!before.some(({ pid }) => pid === descriptor.leaderPid)) {
            throw new Error(
              `${OWNED_PROCESS_GROUP_ERROR}: cleanup handoff lost its exact lead`,
            );
          }
          if (
            process.env.NODE_ENV === "test" &&
            qaEnvironmentValue(
              process.env,
              "TEST_CLEANUP_HANDOFF_SEAL_FAILURE",
            ) === "1"
          ) {
            throw new Error(
              `${OWNED_PROCESS_GROUP_ERROR}: injected cleanup handoff seal failure`,
            );
          }
          const lateForkTrigger = qaEnvironmentValue(
            process.env,
            "TEST_CLEANUP_HANDOFF_LATE_FORK_TRIGGER",
          );
          if (
            pass === 0 &&
            process.env.NODE_ENV === "test" &&
            lateForkTrigger
          ) {
            if (!path.isAbsolute(lateForkTrigger)) {
              throw new Error(
                `${OWNED_PROCESS_GROUP_ERROR}: late-fork trigger must be absolute`,
              );
            }
            const acknowledgement = `${lateForkTrigger}.ack`;
            fs.writeFileSync(lateForkTrigger, "fork\n", {
              flag: "wx",
              mode: 0o600,
            });
            const deadline = Date.now() + PROCESS_IDENTITY_WAIT_MS;
            while (!fs.existsSync(acknowledgement) && Date.now() < deadline) {
              await sleep(POLL_INTERVAL_MS);
            }
            if (!fs.existsSync(acknowledgement)) {
              throw new Error(
                `${OWNED_PROCESS_GROUP_ERROR}: late-fork fixture was not acknowledged`,
              );
            }
          }
          const nonLeaders = exactTerminationOrder(
            before,
            descriptor.leaderPid,
          ).filter(({ pid }) => pid !== descriptor.leaderPid);
          for (const expected of nonLeaders) {
            const state = processController.generationState(expected);
            if (state !== "running") continue;
            if (processController.signalGeneration(expected, "SIGSTOP")) {
              stoppedBySeal.set(expected.pid, expected);
            }
          }
          const running = await waitForExactKernelGenerationsStopped(
            nonLeaders,
            gracePeriods(process.env).termGraceMs,
            processController,
          );
          if (running.length > 0) {
            throw new Error(
              `${OWNED_PROCESS_GROUP_ERROR}: cleanup handoff generations did not stop: ` +
                running.map(({ pid }) => pid).join(","),
            );
          }
          await settleIdentityOnly();
          const sealedProcesses = cleanupHandoffProcesses(
            descriptor,
            known.values(),
            processController,
          );
          if (
            ownedProcessGenerationDigestV1(before) ===
            ownedProcessGenerationDigestV1(sealedProcesses)
          ) {
            const frozen = frozenProcessSnapshot(
              descriptor,
              sealedProcesses,
            );
            clearTimeout(timer);
            sealed = true;
            try {
              checkpointLedger();
              publishFrozen(frozen);
            } catch (error) {
              sealed = false;
              if (
                continuousOwnershipSampling &&
                !nativeObserver &&
                !failure &&
                !stopped
              ) {
                scheduleNextSample();
              }
              throw error;
            }
            return Object.freeze({ frozen, kind: "sealed-cleanup-handoff" });
          }
        }
        throw new Error(
          `${OWNED_PROCESS_GROUP_ERROR}: ownership changed while sealing cleanup handoff`,
        );
      } catch (error) {
        const rollbackFailures = [];
        for (const expected of exactTerminationOrder(
          stoppedBySeal.values(),
          descriptor.leaderPid,
        )) {
          try {
            processController.signalGeneration(expected, "SIGCONT");
          } catch (rollbackFailure) {
            rollbackFailures.push(rollbackFailure);
          }
        }
        if (rollbackFailures.length > 0) {
          throw new AggregateError(
            [error, ...rollbackFailures],
            `${OWNED_PROCESS_GROUP_ERROR}: cleanup handoff seal and rollback both failed`,
          );
        }
        throw error;
      }
    },
    async stop() {
      if (stopped) {
        if (failure) throw failure;
        return;
      }
      clearTimeout(timer);
      clearTimeout(injectedRuntimeFailureTimer);
      if (
        process.env.NODE_ENV === "test" &&
        qaEnvironmentValue(
          process.env,
          "TEST_OWNERSHIP_MONITOR_STOP_FAILURE",
        ) === "1"
      ) {
        const injectedStopFailure = new Error(
          `${OWNED_PROCESS_GROUP_ERROR}: injected ownership monitor stop failure`,
        );
        if (sealed) {
          failure ??= injectedStopFailure;
          reportTerminalFailure(failure);
        } else {
          markUnhealthy(injectedStopFailure);
        }
      }
      if (nativeObserver) await nativeObserver.stop();
      else if (!sealed) await sample();
      stopped = true;
      clearTimeout(timer);
      if (failure) throw failure;
      if (!sealed) {
        try {
          await expireStoppedIdentityOnlyProcesses();
        } catch (error) {
          failure = error;
          reportTerminalFailure(error);
          throw error;
        }
        checkpointLedger();
      }
    },
  };
}
