#!/usr/bin/env node

import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { observeProcessMembers } from "../../lib/process-identity.mjs";
import { isDepartedProcessMember } from "./owned-process-generation.mjs";
import {
  CLEANUP_FAILURE_EXIT_CODE,
  OWNED_PROCESS_GROUP_ERROR,
  PROCESS_IDENTITY_WAIT_MS,
  classifyOwnedProcess,
  exactKernelStartMarker,
  exactProcessControllerForDescriptor,
  kernelStartMarker,
  ledgerProducerExitGraceMs,
  observationMembers,
  positiveInteger,
  processStartMarker,
  writeAtomicJson,
} from "./owned-process-kernel-identity.mjs";
import {
  publishFrozenTerminationRequest,
  readFrozenProcessTree,
  readOwnershipLedger,
} from "./owned-process-ledger.mjs";
import {
  readOwnedProcessGroup,
  removeOwnedDescriptor,
} from "./owned-process-descriptor.mjs";
import {
  freezeOwnedProcessTree,
  verifyOwnedProcessTreeExited,
} from "./owned-process-freeze.mjs";
import {
  observeFrozenOwnedProcessTree,
  terminateAfterOwnerExit,
  terminateFrozenOwnedProcessTree,
  terminateOwnedDescriptorProcesses,
  waitForSupervisorAndComplete,
  waitForSupervisorExit,
} from "./owned-process-termination.mjs";
import {
  leadOwnedProcessGroup,
  supervise,
} from "./owned-process-supervise.mjs";

export {
  OWNED_PROCESS_GENERATION_LIMIT,
  OwnedProcessCleanupHandoffError,
  exactOwnedProcessIdentity,
  macosProcessMarkerCompileArguments,
  observeExactProcessGeneration,
  ownedProcessClosure,
  signalExactProcess,
} from "./owned-process-kernel-identity.mjs";
export {
  readFrozenProcessTree,
  readOwnedProcessLedger,
  readOwnedProcessLedgerForCleanup,
  readOwnedProcessLedgerForRetirement,
} from "./owned-process-ledger.mjs";
export { readOwnedProcessGroup } from "./owned-process-descriptor.mjs";
export { startupLeaderFromMessage } from "./owned-process-lead-handshake.mjs";
export {
  exactTerminationOrder,
  freezeOwnedProcessTree,
  verifyOwnedProcessTreeExited,
  verifySealedCleanupHandoffExited,
} from "./owned-process-freeze.mjs";
export {
  recoverIdentityOnlyOwnedProcessTree,
  releaseLeadForCleanupHandoff,
  stopOwnershipMonitorThenCleanup,
  stopOwnershipMonitorThenHandoffOnTerminationFailure,
  terminateFrozenOwnedProcessTree,
  terminateOwnedProcessGroup,
  terminateSealedCleanupHandoff,
} from "./owned-process-termination.mjs";
export { startOwnershipLedgerSampler } from "./owned-process-ledger-sampler.mjs";
export { supervise } from "./owned-process-supervise.mjs";

async function terminateFromDescriptor(descriptorPath, expectedSupervisorPid) {
  if (!fs.existsSync(descriptorPath)) return;
  const descriptor = readOwnedProcessGroup(
    descriptorPath,
    expectedSupervisorPid,
  );
  await terminateOwnedDescriptorProcesses(descriptor);
  await waitForSupervisorAndComplete(descriptor);
}

async function freezeFromDescriptor(
  descriptorPath,
  expectedSupervisorPid,
  snapshotPath,
  includeDetachedOwnedGenerations = true,
) {
  const descriptor = readOwnedProcessGroup(
    descriptorPath,
    expectedSupervisorPid,
  );
  await freezeOwnedProcessTree(descriptor, {
    includeDetachedOwnedGenerations,
    publishFrozen: (frozen) => writeAtomicJson(snapshotPath, frozen),
  });
}

async function terminateFrozenFromDescriptor(
  descriptorPath,
  expectedSupervisorPid,
  snapshotPath,
) {
  const descriptor = readOwnedProcessGroup(
    descriptorPath,
    expectedSupervisorPid,
  );
  const frozen = readFrozenProcessTree(snapshotPath, descriptor);
  const processController = exactProcessControllerForDescriptor(
    descriptor.descriptorPath,
  );
  const expectedSupervisor = {
    kernelStartMarker: descriptor.supervisorKernelStartMarker,
    pid: descriptor.supervisorPid,
    startMarker: descriptor.supervisorStartMarker,
  };
  const supervisorState = processController.generationState(
    expectedSupervisor,
  );
  if (supervisorState !== "gone") {
    if (supervisorState !== "running") {
      throw new Error(
        `${OWNED_PROCESS_GROUP_ERROR}: frozen cleanup supervisor is not running`,
      );
    }
    await observeFrozenOwnedProcessTree(descriptor, frozen);
    publishFrozenTerminationRequest(descriptor, frozen);
    // The live supervisor owns both the ledger and the lead IPC lifecycle.
    // Ask it to terminate its tree so an externally killed lead cannot look
    // identical to an uncommanded protocol disconnect.
    if (
      !processController.signalGeneration(expectedSupervisor, "SIGTERM") &&
      processController.generationState(expectedSupervisor) !== "gone"
    ) {
      throw new Error(
        `${OWNED_PROCESS_GROUP_ERROR}: exact frozen cleanup request was not delivered`,
      );
    }
    await waitForSupervisorExit(
      descriptor,
      ledgerProducerExitGraceMs(process.env),
    );
    return;
  }
  await terminateFrozenOwnedProcessTree(descriptor, frozen);
}

async function verifyExitedFromDescriptor(
  descriptorPath,
  expectedSupervisorPid,
) {
  const descriptor = readOwnedProcessGroup(
    descriptorPath,
    expectedSupervisorPid,
  );
  return verifyOwnedProcessTreeExited(descriptor);
}

async function livePidBelongsToOwnedTree(
  descriptorPath,
  expectedSupervisorPid,
  rawPid,
) {
  const descriptor = readOwnedProcessGroup(
    descriptorPath,
    expectedSupervisorPid,
  );
  const pid = positiveInteger(rawPid, "foreground process pid");
  const pointScope = { kind: "point", pids: [pid] };
  const pointMembers = observationMembers(
    await observeProcessMembers(pointScope, {
      timeoutMs: PROCESS_IDENTITY_WAIT_MS,
    }),
    { kind: "point", requestedPids: [pid] },
    "foreground process identity",
  );
  const foreground = pointMembers.find((member) => member.pid === pid);
  if (isDepartedProcessMember(foreground)) return false;
  return readOwnershipLedger(descriptor).some((expected) =>
    classifyOwnedProcess(expected, pointMembers, "foreground ownership").kind ===
      "current"
  );
}

async function completeFromDescriptor(
  descriptorPath,
  expectedSupervisorPid,
) {
  const descriptor = readOwnedProcessGroup(
    descriptorPath,
    expectedSupervisorPid,
  );
  await verifyOwnedProcessTreeExited(descriptor);
  removeOwnedDescriptor(descriptor.descriptorPath, descriptor);
}

function parseRunArguments(args) {
  const separator = args.indexOf("--");
  if (separator !== 1) {
    throw new Error(
      `${OWNED_PROCESS_GROUP_ERROR}: usage: run|run-observed|run-contained <descriptor> -- <command> [args...]`,
    );
  }
  return {
    args: args.slice(separator + 2),
    command: args[separator + 1],
    descriptorPath: path.resolve(args[0]),
  };
}

async function main() {
  const [operation, ...args] = process.argv.slice(2);
  if (operation === "lead") {
    if (!args[0] || args[1] !== "--" || !args[2]) {
      throw new Error(
        `${OWNED_PROCESS_GROUP_ERROR}: usage: lead <descriptor> -- <command> [args...]`,
      );
    }
    process.exitCode = await leadOwnedProcessGroup(
      path.resolve(args[0]),
      args[2],
      args.slice(3),
    );
    return;
  }
  if (
    operation === "run" ||
    operation === "run-observed" ||
    operation === "run-contained"
  ) {
    if (operation === "run-contained" && process.platform !== "linux") {
      throw new Error(
        `${OWNED_PROCESS_GROUP_ERROR}: hard containment is unavailable on ${process.platform}`,
      );
    }
    const parsed = parseRunArguments(args);
    process.exitCode = await supervise(
      parsed.descriptorPath,
      parsed.command,
      parsed.args,
      {
        hardContainment: operation === "run-contained",
        terminateDetachedOwnedGenerations: operation !== "run",
      },
    );
    return;
  }
  if (operation === "inspect") {
    const [descriptorPath, expectedSupervisorPid] = args;
    const descriptor = readOwnedProcessGroup(
      path.resolve(descriptorPath),
      expectedSupervisorPid,
    );
    process.stdout.write(String(descriptor.groupId));
    return;
  }
  if (operation === "contains-live-pid") {
    const [descriptorPath, expectedSupervisorPid, pid] = args;
    process.exitCode = (await livePidBelongsToOwnedTree(
      path.resolve(descriptorPath),
      expectedSupervisorPid,
      pid,
    ))
      ? 0
      : 1;
    return;
  }
  if (operation === "terminate") {
    const [descriptorPath, expectedSupervisorPid] = args;
    await terminateFromDescriptor(
      path.resolve(descriptorPath),
      expectedSupervisorPid,
    );
    return;
  }
  if (operation === "terminate-after-owner-exit") {
    const [
      descriptorPath,
      expectedSupervisorPid,
      launchOwnerPid,
      launchOwnerStartMarker,
      launchOwnerKernelStartMarker,
    ] = args;
    await terminateAfterOwnerExit(
      path.resolve(descriptorPath),
      expectedSupervisorPid,
      {
        kernelStartMarker: exactKernelStartMarker(
          launchOwnerKernelStartMarker,
          "cleanup launch owner kernel start marker",
          "cleanup launch ownership",
        ),
        pid: positiveInteger(
          launchOwnerPid,
          "cleanup launch owner pid",
        ),
        startMarker: processStartMarker(
          launchOwnerStartMarker,
          "cleanup launch owner start marker",
        ),
      },
    );
    return;
  }
  if (operation === "freeze" || operation === "freeze-group") {
    const [descriptorPath, expectedSupervisorPid, snapshotPath] = args;
    await freezeFromDescriptor(
      path.resolve(descriptorPath),
      expectedSupervisorPid,
      path.resolve(snapshotPath),
      operation === "freeze",
    );
    return;
  }
  if (operation === "terminate-frozen") {
    const [descriptorPath, expectedSupervisorPid, snapshotPath] = args;
    await terminateFrozenFromDescriptor(
      path.resolve(descriptorPath),
      expectedSupervisorPid,
      path.resolve(snapshotPath),
    );
    return;
  }
  if (operation === "verify-exited") {
    const [descriptorPath, expectedSupervisorPid] = args;
    const receipt = await verifyExitedFromDescriptor(
      path.resolve(descriptorPath),
      expectedSupervisorPid,
    );
    process.stdout.write(`${JSON.stringify(receipt)}\n`);
    return;
  }
  if (operation === "complete") {
    const [descriptorPath, expectedSupervisorPid] = args;
    await completeFromDescriptor(
      path.resolve(descriptorPath),
      expectedSupervisorPid,
    );
    return;
  }
  throw new Error(
    `${OWNED_PROCESS_GROUP_ERROR}: expected run, run-observed, run-contained, inspect, freeze, freeze-group, terminate-frozen, terminate-after-owner-exit, verify-exited, complete, or terminate`,
  );
}

if (
  process.argv[1] &&
  path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)
) {
  try {
    await main();
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    process.exitCode = CLEANUP_FAILURE_EXIT_CODE;
  }
}
