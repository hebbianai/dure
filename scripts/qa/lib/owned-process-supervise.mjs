import { spawn } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { macosProcessMarkerToolPath } from "./macos-ownership-observer.mjs";
import { qaEnvironmentValue } from "./qa-environment.mjs";
import {
  HARD_CONTAINMENT_KINDS,
  LINUX_PROCESS_BOUNDARY,
  LIVENESS_WITNESS_FD,
  LIVENESS_WITNESS_VERSION,
  LIVENESS_WITNESS_WAIT_MS,
  OWNED_PROCESS_GROUP_ERROR,
  OWNED_PROCESS_GROUP_SCRIPT,
  POLL_INTERVAL_MS,
  PROCESS_IDENTITY_WAIT_MS,
  SCHEMA_VERSION,
  boundedMilliseconds,
  cleanupHandoffSnapshotPath,
  commandTimeoutMilliseconds,
  exactGenerationIsLive,
  exactProcessControllerForDescriptor,
  gracePeriods,
  kernelStartMarker,
  signalExactProcess,
  sleep,
  waitForProcessIdentity,
  writeAtomicJson,
} from "./owned-process-kernel-identity.mjs";
import {
  ownershipLedgerPath,
  readOwnedProcessLedgerForRetirement,
  removeOwnershipLedgerDeltas,
} from "./owned-process-ledger.mjs";
import {
  removeOwnedDescriptor,
  signalExitCode,
  writeDescriptor,
} from "./owned-process-descriptor.mjs";
import {
  acknowledgeLeadStartup,
  awaitDisconnectedSupervisorCleanup,
  inheritedLivenessWitness,
  publishCommandGateIdentity,
  publishLeadCommandOutcome,
  publishLeadStartupIdentity,
  startupLaunchOwnerFromEnvironment,
  startupLeaderFromMessage,
  waitForLeadCommandOutcome,
  waitForLeadStartupIdentity,
  waitForSupervisorDisconnect,
} from "./owned-process-lead-handshake.mjs";
import { verifySealedCleanupHandoffExited } from "./owned-process-freeze.mjs";
import {
  recoverIdentityOnlyOwnedProcessTree,
  releaseLeadForCleanupHandoff,
  stopOwnershipMonitorThenCleanup,
  stopOwnershipMonitorThenHandoffOnTerminationFailure,
  terminateOwnedDescriptorProcesses,
} from "./owned-process-termination.mjs";
import { startOwnershipLedgerSampler } from "./owned-process-ledger-sampler.mjs";

export async function supervise(
  descriptorPath,
  command,
  args,
  {
    beforeWitnessCheck = async () => {},
    commandCancellationPath: requestedCommandCancellationPath,
    commandTimeoutMs: requestedCommandTimeoutMs,
    continuousOwnershipSampling = true,
    hardContainment = false,
    livenessWitnessWaitMs = LIVENESS_WITNESS_WAIT_MS,
    onVerifiedCleanupHandoff,
    publishDescriptor = writeDescriptor,
    removeDescriptorOnExit = false,
    spawnCommand = spawn,
    terminateDetachedOwnedGenerations = false,
  } = {},
) {
  if (!command) {
    throw new Error(
      `${OWNED_PROCESS_GROUP_ERROR}: expected a command after --`,
    );
  }
  const commandTimeoutMs = commandTimeoutMilliseconds(
    requestedCommandTimeoutMs,
  );
  const commandCancellationPath = requestedCommandCancellationPath
    ? path.resolve(requestedCommandCancellationPath)
    : undefined;
  if (commandCancellationPath === path.resolve(descriptorPath)) {
    throw new Error(
      `${OWNED_PROCESS_GROUP_ERROR}: command cancellation path must differ from the descriptor`,
    );
  }
  const launchOwnerPid = process.ppid;
  const processController = exactProcessControllerForDescriptor(
    descriptorPath,
  );
  let launchOwner;
  try {
    launchOwner = await waitForProcessIdentity(launchOwnerPid);
  } catch (error) {
    fs.rmSync(macosProcessMarkerToolPath(descriptorPath), { force: true });
    throw error;
  }
  const leadArguments = [
    OWNED_PROCESS_GROUP_SCRIPT,
    "lead",
    path.resolve(descriptorPath),
    "--",
    command,
    ...args,
  ];
  const usesLinuxSubreaper = process.platform === "linux" && hardContainment;
  const leadExecutable = usesLinuxSubreaper
    ? "python3"
    : process.execPath;
  const leadExecutableArguments = usesLinuxSubreaper
    ? [
        LINUX_PROCESS_BOUNDARY,
        "subreaper-exec",
        process.execPath,
        ...leadArguments,
      ]
    : leadArguments;
  const child = spawnCommand(leadExecutable, leadExecutableArguments, {
    cwd: process.cwd(),
    detached: true,
    env: {
      ...process.env,
      DURE_QA_LAUNCH_OWNER_KERNEL_START_MARKER:
        launchOwner.kernelStartMarker,
      DURE_QA_LAUNCH_OWNER_PID: String(launchOwner.pid),
      DURE_QA_LAUNCH_OWNER_START_MARKER:
        launchOwner.startMarker,
      DURE_QA_LIVENESS_WITNESS_FD: String(LIVENESS_WITNESS_FD),
      HEBBIAN_QA_LAUNCH_OWNER_KERNEL_START_MARKER:
        launchOwner.kernelStartMarker,
      HEBBIAN_QA_LAUNCH_OWNER_PID: String(launchOwner.pid),
      HEBBIAN_QA_LAUNCH_OWNER_START_MARKER:
        launchOwner.startMarker,
      HEBBIAN_QA_LIVENESS_WITNESS_FD: String(LIVENESS_WITNESS_FD),
    },
    stdio: ["inherit", "inherit", "inherit", "pipe", "ipc"],
  });
  const leaderExit = new Promise((resolve) => {
    let settled = false;
    const finish = (value) => {
      if (settled) return;
      settled = true;
      resolve(value);
    };
    child.once("error", (error) => {
      finish({ signal: null, spawnError: error, status: null });
    });
    child.once("exit", (status, signal) => {
      finish({ signal, spawnError: null, status });
    });
  });
  const witness = inheritedLivenessWitness(child);
  if (!Number.isSafeInteger(child.pid) || child.pid <= 1) {
    if (child.connected) child.disconnect();
    const result = await leaderExit;
    throw result.spawnError ?? new Error(
      `${OWNED_PROCESS_GROUP_ERROR}: command started without a process identity`,
    );
  }

  let descriptor;
  let commandOutcome;
  let leader;
  let ledgerSampler;
  let ownerMonitor;
  let commandCancellationMonitor;
  let commandTimeoutTimer;
  let commandLifecycleOpen = true;
  let commandTimedOut = false;
  let injectedTerminationTimer;
  let injectedOverlappingMonitorFailure = false;
  let requestedSignal = null;
  let termination;
  let reportTerminationOutcome;
  const terminationOutcome = new Promise((resolve) => {
    reportTerminationOutcome = resolve;
  });
  const signalHandlers = new Map();
  const requestTermination = (signal) => {
    requestedSignal ??= signal;
    if (descriptor && !termination) {
      termination =
        process.env.NODE_ENV === "test" &&
        signal === "SIGHUP" &&
        qaEnvironmentValue(
          process.env,
          "TEST_OWNER_LOSS_TERMINATION_FAILURE",
        ) === "1"
          ? Promise.reject(
              new Error(
                `${OWNED_PROCESS_GROUP_ERROR}: injected owner-loss termination failure`,
              ),
            )
          : terminateOwnedDescriptorProcesses(descriptor, {
              allowUnhealthyLedger: true,
            });
      reportTerminationOutcome(
        termination.then(
          () => ({ kind: "termination" }),
          (error) => ({ error, kind: "termination-failure" }),
        ),
      );
      if (
        !injectedOverlappingMonitorFailure &&
        ledgerSampler &&
        process.env.NODE_ENV === "test" &&
        qaEnvironmentValue(
          process.env,
          "TEST_REQUEST_TERMINATION_BEFORE_MONITOR_FAILURE",
        ) === "1" &&
        qaEnvironmentValue(
          process.env,
          "TEST_OWNERSHIP_MONITOR_RUNTIME_FAILURE",
        ) === "1"
      ) {
        injectedOverlappingMonitorFailure = true;
        // Keep this overlap causally ordered instead of relying on two wall
        // clock timers. Under an admitted full script gate, startup can be
        // delayed long enough for a nominally later timer to fire before the
        // termination hook even exists.
        ledgerSampler.invalidate(
          new Error(
            `${OWNED_PROCESS_GROUP_ERROR}: injected ownership monitor runtime failure after termination request`,
          ),
        );
      }
    }
  };
  const stopRuntimeMonitors = () => {
    commandLifecycleOpen = false;
    if (ownerMonitor) {
      clearInterval(ownerMonitor);
      ownerMonitor = undefined;
    }
    clearInterval(commandCancellationMonitor);
    clearTimeout(injectedTerminationTimer);
    clearTimeout(commandTimeoutTimer);
    for (const [signal, handler] of signalHandlers) {
      process.off(signal, handler);
    }
    signalHandlers.clear();
  };
  try {
    const publishedLeader = startupLeaderFromMessage(
      await waitForLeadStartupIdentity(child),
      child.pid,
    );
    const observedLeader = await waitForProcessIdentity(child.pid);
    if (
      !observedLeader ||
      observedLeader.groupId !== publishedLeader.groupId ||
      observedLeader.parentPid !== publishedLeader.parentPid ||
      observedLeader.sessionId !== publishedLeader.sessionId ||
      observedLeader.startMarker !== publishedLeader.startMarker ||
      observedLeader.kernelStartMarker !==
        publishedLeader.kernelStartMarker
    ) {
      throw new Error(
        `${OWNED_PROCESS_GROUP_ERROR}: startup leader identity changed before publication`,
      );
    }
    leader = observedLeader;
    const supervisor = await waitForProcessIdentity(process.pid);
    if (!leader || !supervisor) {
      throw new Error(
        `${OWNED_PROCESS_GROUP_ERROR}: process generation disappeared during launch`,
      );
    }
    descriptor = {
      descriptorPath: path.resolve(descriptorPath),
      groupId: child.pid,
      ...(hardContainment &&
      HARD_CONTAINMENT_KINDS.has(process.platform)
        ? {
            hardContainmentKind:
              HARD_CONTAINMENT_KINDS.get(process.platform),
          }
        : {}),
      leaderKernelStartMarker: leader.kernelStartMarker,
      leaderPid: child.pid,
      leaderStartMarker: leader.startMarker,
      schemaVersion: SCHEMA_VERSION,
      livenessWitnessVersion: LIVENESS_WITNESS_VERSION,
      supervisorPid: process.pid,
      supervisorKernelStartMarker: supervisor.kernelStartMarker,
      supervisorStartMarker: supervisor.startMarker,
      terminateDetachedOwnedGenerations,
    };
    ledgerSampler = await startOwnershipLedgerSampler(
      descriptor,
      [leader],
      continuousOwnershipSampling,
    );
    publishDescriptor(descriptorPath, descriptor);
    if (
      process.env.NODE_ENV === "test" &&
      qaEnvironmentValue(
        process.env,
        "TEST_OWNERSHIP_MONITOR_FAIL_BEFORE_ACK",
      ) === "1"
    ) {
      const injectedFailure = new Error(
        `${OWNED_PROCESS_GROUP_ERROR}: injected ownership monitor startup failure`,
      );
      ledgerSampler.invalidate(injectedFailure);
      throw injectedFailure;
    }
    if (
      process.ppid !== launchOwnerPid ||
      !exactGenerationIsLive(
        launchOwner,
        processController,
      )
    ) {
      throw new Error(
        `${OWNED_PROCESS_GROUP_ERROR}: launch owner disappeared before command readiness`,
      );
    }
    for (const signal of ["SIGHUP", "SIGINT", "SIGTERM"]) {
      const handler = () => requestTermination(signal);
      process.on(signal, handler);
      signalHandlers.set(signal, handler);
    }
    if (
      process.env.NODE_ENV === "test" &&
      qaEnvironmentValue(
        process.env,
        "TEST_REQUEST_TERMINATION_BEFORE_MONITOR_FAILURE",
      ) === "1"
    ) {
      injectedTerminationTimer = setTimeout(
        () => requestTermination("SIGTERM"),
        0,
      );
    }
    const ownerMonitorIntervalMs = boundedMilliseconds(
      qaEnvironmentValue(
        process.env,
        "TEST_OWNER_MONITOR_INTERVAL_MS",
      ),
      100,
      "DURE_QA_TEST_OWNER_MONITOR_INTERVAL_MS",
    );
    ownerMonitor = setInterval(() => {
      // The kernel reparents this already-running supervisor when its launch
      // owner exits; PID reuse cannot make it a child of the replacement.
      // The exact owner generation was established above, so polling `ppid`
      // detects later loss without spawning a full process census or helper.
      if (process.ppid !== launchOwnerPid) {
        requestTermination("SIGHUP");
      }
    }, ownerMonitorIntervalMs);
    const requestCommandCancellation = () => {
      if (commandCancellationPath && fs.existsSync(commandCancellationPath)) {
        requestTermination("SIGTERM");
      }
    };
    if (commandCancellationPath) {
      commandCancellationMonitor = setInterval(
        requestCommandCancellation,
        POLL_INTERVAL_MS,
      );
      requestCommandCancellation();
    }
    commandOutcome = waitForLeadCommandOutcome(child, leader, async (gate) => {
      const admittedGate = await ledgerSampler.admitCommandGate(gate);
      if (!commandLifecycleOpen) {
        throw new Error(
          `${OWNED_PROCESS_GROUP_ERROR}: command admission completed after lifecycle closure`,
        );
      }
      requestCommandCancellation();
      if (requestedSignal !== null) {
        throw new Error(
          `${OWNED_PROCESS_GROUP_ERROR}: command execution was cancelled before admission`,
        );
      }
      if (
        process.ppid !== launchOwnerPid ||
        !exactGenerationIsLive(
          launchOwner,
          processController,
        )
      ) {
        throw new Error(
          `${OWNED_PROCESS_GROUP_ERROR}: launch owner disappeared before command execution`,
        );
      }
      if (commandTimeoutMs !== undefined) {
        commandTimeoutTimer = setTimeout(() => {
          if (!commandLifecycleOpen || requestedSignal !== null) return;
          commandTimedOut = true;
          requestTermination("SIGTERM");
        }, commandTimeoutMs);
      }
      return admittedGate;
    });
    if (requestedSignal === null) {
      await acknowledgeLeadStartup(child, leader, launchOwner);
    }
  } catch (error) {
    const startupSignal = requestedSignal;
    try {
      stopRuntimeMonitors();
      const cleanupStartup = async (monitorFailure) => {
        if (descriptor) {
          termination ??= terminateOwnedDescriptorProcesses(descriptor, {
            allowUnhealthyLedger:
              monitorFailure !== undefined || ledgerSampler === undefined,
          });
          await termination;
        } else if (leader) {
          signalExactProcess(leader, "SIGKILL", processController);
        } else if (child.connected) {
          child.disconnect();
        }
        const rollbackOutcome = await Promise.race([
          leaderExit,
          sleep(PROCESS_IDENTITY_WAIT_MS).then(() => null),
        ]);
        if (!rollbackOutcome) {
          throw new Error(
            `${OWNED_PROCESS_GROUP_ERROR}: unproven startup leader did not exit after handshake closure`,
          );
        }
        if (descriptor) {
          removeOwnershipLedgerDeltas(descriptor.descriptorPath);
          fs.rmSync(ownershipLedgerPath(descriptor.descriptorPath), {
            force: true,
          });
          fs.rmSync(macosProcessMarkerToolPath(descriptor.descriptorPath), {
            force: true,
          });
        } else {
          fs.rmSync(macosProcessMarkerToolPath(descriptorPath), { force: true });
        }
      };
      if (ledgerSampler) {
        await stopOwnershipMonitorThenCleanup(
          ledgerSampler,
          cleanupStartup,
        );
      } else {
        await cleanupStartup(descriptor ? error : undefined);
      }
    } catch (cleanupError) {
      child.unref();
      throw new Error(
        `${OWNED_PROCESS_GROUP_ERROR}: launch failed and rollback failed: ${
          cleanupError instanceof Error
            ? cleanupError.message
            : String(cleanupError)
        }`,
        { cause: error },
      );
    }
    if (startupSignal) {
      if (removeDescriptorOnExit && descriptor) {
        removeOwnedDescriptor(descriptor.descriptorPath, descriptor);
      }
      return commandTimedOut ? 124 : signalExitCode(startupSignal);
    }
    throw error;
  }

  const supervisedOutcome = await Promise.race([
    commandOutcome.then((result) => ({ kind: "command", result })),
    leaderExit.then((result) => ({ kind: "leader", result })),
    ledgerSampler.terminalFailure.then((error) => ({
      error,
      kind: "ownership-monitor-failure",
    })),
    terminationOutcome,
  ]);
  const result = supervisedOutcome.result;
  clearTimeout(commandTimeoutTimer);
  let sealedCleanupHandoff;
  let cleanupSealFailure;
  let reaperFailure;
  let reaperUsedSealedSnapshot = false;
  if (supervisedOutcome.kind === "termination-failure") {
    try {
      sealedCleanupHandoff = await ledgerSampler.sealCleanupHandoff((frozen) =>
        writeAtomicJson(
          cleanupHandoffSnapshotPath(descriptor.descriptorPath),
          frozen,
        ),
      );
    } catch (error) {
      cleanupSealFailure = new AggregateError(
        [supervisedOutcome.error, error],
        `${OWNED_PROCESS_GROUP_ERROR}: termination failed before cleanup handoff could be sealed`,
      );
    }
    if (sealedCleanupHandoff) {
      reaperUsedSealedSnapshot = true;
      try {
        await beforeWitnessCheck({
          descriptor,
          ownedProcesses: sealedCleanupHandoff.frozen.processes,
          requestedSignal,
        });
      } catch (error) {
        reaperFailure = error;
      }
    }
  }
  stopRuntimeMonitors();
  let cleanupHandoffFailure;
  try {
    cleanupHandoffFailure =
      await stopOwnershipMonitorThenHandoffOnTerminationFailure(
        ledgerSampler,
        async (monitorFailure) => {
          if (cleanupSealFailure) throw cleanupSealFailure;
          await (termination ??
            terminateOwnedDescriptorProcesses(descriptor, {
              allowUnhealthyLedger: monitorFailure !== undefined,
            }));
        },
        sealedCleanupHandoff,
      );
    if (!cleanupHandoffFailure) {
      // The observer can seal one final identity-only fork after termination
      // begins. Reconcile that tail only after its producer has stopped, so
      // retirement reads one complete canonical ledger.
      await recoverIdentityOnlyOwnedProcessTree(descriptor);
    }
  } catch (error) {
    if (!reaperFailure) throw error;
    throw new AggregateError(
      [reaperFailure, error],
      `${OWNED_PROCESS_GROUP_ERROR}: reaper and cleanup handoff both failed`,
    );
  } finally {
    releaseLeadForCleanupHandoff(child);
  }
  try {
    if (!reaperUsedSealedSnapshot) {
      await beforeWitnessCheck({
        descriptor,
        ownedProcesses: readOwnedProcessLedgerForRetirement(descriptor),
        requestedSignal,
      });
    }
  } catch (error) {
    if (!cleanupHandoffFailure) throw error;
    reaperFailure = error;
  }
  let witnessFailure;
  try {
    await witness.assertClosedWithin(
      boundedMilliseconds(
        livenessWitnessWaitMs,
        LIVENESS_WITNESS_WAIT_MS,
        "liveness witness wait",
      ),
    );
  } catch (error) {
    if (!cleanupHandoffFailure) throw error;
    witnessFailure = error;
  }
  if (cleanupHandoffFailure) {
    let completionFailure;
    if (!reaperFailure && !witnessFailure) {
      try {
        if (
          process.env.NODE_ENV === "test" &&
          qaEnvironmentValue(
            process.env,
            "TEST_CLEANUP_HANDOFF_COMPLETION_OBSERVATION_FAILURE",
          ) === "1"
        ) {
          throw new Error(
            `${OWNED_PROCESS_GROUP_ERROR}: injected sealed cleanup completion observation failure`,
          );
        }
        await verifySealedCleanupHandoffExited(
          sealedCleanupHandoff.frozen,
          processController,
          gracePeriods(process.env).killGraceMs,
        );
        if (onVerifiedCleanupHandoff) {
          await onVerifiedCleanupHandoff();
        } else {
          removeOwnedDescriptor(descriptor.descriptorPath, descriptor);
        }
      } catch (error) {
        completionFailure = error;
      }
    }
    if (reaperFailure || witnessFailure || completionFailure) {
      throw new AggregateError(
        [
          cleanupHandoffFailure,
          reaperFailure,
          witnessFailure,
          completionFailure,
        ].filter(Boolean),
        `${OWNED_PROCESS_GROUP_ERROR}: cleanup handoff did not reach verified completion`,
      );
    }
    throw cleanupHandoffFailure;
  }
  if (
    removeDescriptorOnExit ||
    !exactGenerationIsLive(launchOwner, processController)
  ) {
    removeOwnedDescriptor(descriptor.descriptorPath, descriptor);
  }

  if (commandTimedOut) return 124;
  if (requestedSignal) return signalExitCode(requestedSignal);
  if (result.spawnError) throw result.spawnError;
  if (result.signal) return signalExitCode(result.signal);
  return result.status ?? 1;
}

export async function leadOwnedProcessGroup(descriptorPath, command, args) {
  const witnessFd = Number(
    qaEnvironmentValue(process.env, "LIVENESS_WITNESS_FD"),
  );
  if (witnessFd !== LIVENESS_WITNESS_FD) {
    throw new Error(
      `${OWNED_PROCESS_GROUP_ERROR}: inherited liveness witness is unavailable`,
    );
  }
  const launchOwner = startupLaunchOwnerFromEnvironment(process.env);
  const processController = exactProcessControllerForDescriptor(
    descriptorPath,
  );
  const leader = await waitForProcessIdentity(process.pid);
  if (!leader || leader.groupId !== process.pid) {
    throw new Error(
      `${OWNED_PROCESS_GROUP_ERROR}: startup leader could not prove its exact process generation`,
    );
  }
  const supervisorDisconnected = waitForSupervisorDisconnect();
  try {
    await publishLeadStartupIdentity(leader, launchOwner);
  } catch (error) {
    if (!process.connected) {
      if (fs.existsSync(descriptorPath)) {
        return awaitDisconnectedSupervisorCleanup(
          descriptorPath,
          leader.parentPid,
          launchOwner,
          processController,
        );
      }
      fs.rmSync(macosProcessMarkerToolPath(descriptorPath), { force: true });
    }
    throw error;
  }
  if (qaEnvironmentValue(process.env, "TEST_ACK_MARKER") === "1") {
    fs.writeFileSync(
      `${path.resolve(descriptorPath)}.startup-ack`,
      `${process.pid}\n`,
      {
        flag: "wx",
        mode: 0o600,
      },
    );
  }
  const postAcknowledgeDelayMs = boundedMilliseconds(
    qaEnvironmentValue(process.env, "TEST_POST_ACK_DELAY_MS"),
    0,
    "DURE_QA_TEST_POST_ACK_DELAY_MS",
  );
  if (postAcknowledgeDelayMs > 0) {
    await sleep(postAcknowledgeDelayMs);
  }
  const gateExecutable =
    process.platform === "linux"
      ? "python3"
      : macosProcessMarkerToolPath(descriptorPath);
  const gateArguments =
    process.platform === "linux"
      ? [LINUX_PROCESS_BOUNDARY, "exec-gate", command, ...args]
      : ["exec-gate", command, ...args];
  const child = spawn(
    gateExecutable,
    gateArguments,
    {
      cwd: process.cwd(),
      detached: false,
      env: process.env,
      // fd 0 is reserved for the admission gate until exec. Preserve the
      // lead's actual stdin on fd 4; `"inherit"` here would inherit lead fd 4,
      // which is its supervisor IPC channel.
      stdio: ["pipe", "inherit", "inherit", witnessFd, 0],
    },
  );
  const commandOutcome = new Promise((resolve) => {
    let settled = false;
    const finish = (value) => {
      if (settled) return;
      settled = true;
      resolve(value);
    };
    child.once("error", (error) => {
      finish({ signal: null, spawnError: error, status: null });
    });
    child.once("exit", (status, signal) => {
      finish({ signal, spawnError: null, status });
    });
  });
  if (!Number.isSafeInteger(child.pid) || child.pid <= 1) {
    throw new Error(
      `${OWNED_PROCESS_GROUP_ERROR}: command gate has no process identity`,
    );
  }
  const gate = { pid: child.pid };
  await publishCommandGateIdentity(gate, leader);
  await new Promise((resolve, reject) => {
    const onError = (error) => {
      child.stdin.off("finish", onFinish);
      reject(error);
    };
    const onFinish = () => {
      child.stdin.off("error", onError);
      resolve();
    };
    child.stdin.once("error", onError);
    child.stdin.once("finish", onFinish);
    child.stdin.end("G");
  });
  const first = await Promise.race([
    commandOutcome.then((result) => ({ kind: "command-outcome", result })),
    supervisorDisconnected.then(() => ({
      kind: "supervisor-disconnected",
    })),
  ]);
  if (first.kind === "supervisor-disconnected") {
    child.unref();
    return awaitDisconnectedSupervisorCleanup(
      descriptorPath,
      leader.parentPid,
      launchOwner,
      processController,
    );
  }
  const { result } = first;
  if (!process.connected) {
    return awaitDisconnectedSupervisorCleanup(
      descriptorPath,
      leader.parentPid,
      launchOwner,
      processController,
    );
  }
  try {
    await publishLeadCommandOutcome(leader, result);
  } catch (error) {
    if (!process.connected) {
      return awaitDisconnectedSupervisorCleanup(
        descriptorPath,
        leader.parentPid,
        launchOwner,
        processController,
      );
    }
    throw error;
  }
  await supervisorDisconnected;
  return awaitDisconnectedSupervisorCleanup(
    descriptorPath,
    leader.parentPid,
    launchOwner,
    processController,
  );
}
